//! 队列快照只产生待取回提示。场景与树由用户发起的「取回工作」更新。
use super::{
    data, logs, queue_schedule::Schedule, source_versions::SourceVersions,
    update_notice::PendingUpdates,
};
use chrono::{DateTime, Utc};
use plant_ui::task_queue::{self, Poll, Vm};
use std::{collections::HashSet, sync::mpsc::Sender};
use web_time::{Duration, Instant};

struct Request {
    id: u64,
    base: String,
    include_status: bool,
}

#[derive(Default)]
pub(super) struct QueuePoll {
    schedule: Schedule,
    next_id: u64,
    pending: Option<Request>,
    retired_base: Option<String>,
    versions: SourceVersions,
    observed_at: Option<DateTime<Utc>>,
    baselined: bool,
    finished: HashSet<String>,
    updates: PendingUpdates,
    fetch_mark: Option<u64>,
    mismatch_said: bool,
}

/// 唯一需要宿主执行的副作用。这里没有重查树或重装模型的入口。
#[derive(Default, Debug)]
pub(super) struct Accepted {
    pub check_index: bool,
    pub status_updated: bool,
    pub mismatch: Option<String>,
}

impl QueuePoll {
    pub fn refresh(&mut self) {
        self.schedule.refresh();
    }

    pub fn monitoring_changed(&mut self) {
        self.pending = None;
        self.updates.set_processing(false);
        self.refresh();
    }

    /// 换模型服务时保留当前树的读取时刻。重连数据源时则等新树给出时刻。
    pub fn reset_endpoint(&mut self, queue: &mut Vm) {
        // 不能重置请求编号，即使 A → B → A 也不能认领第一次 A 的回包。
        *self = Self {
            next_id: self.next_id,
            observed_at: self.observed_at,
            ..Self::default()
        };
        let mut empty = Vm::new(queue.read_face);
        empty.monitoring_off = queue.monitoring_off;
        empty.feed = std::mem::take(&mut queue.feed);
        // 连上数据源之前，Vm::adopt 显示的只是上一台服务自报的项目名。
        if self.observed_at.is_some() {
            empty.project = std::mem::take(&mut queue.project);
            empty.mdb = std::mem::take(&mut queue.mdb);
            empty.namespace = std::mem::take(&mut queue.namespace);
            empty.design_dbnums = std::mem::take(&mut queue.design_dbnums);
        }
        *queue = empty;
    }

    pub fn observe_tree(&mut self, observed_at: Option<DateTime<Utc>>) {
        self.observed_at = observed_at;
        self.baselined = false;
    }

    pub fn updates(&self) -> &PendingUpdates {
        &self.updates
    }

    pub fn begin_fetch(&mut self) {
        self.fetch_mark = (!self.updates.processing()).then(|| self.updates.begin_fetch());
    }

    pub fn finish_fetch(&mut self, success: bool) {
        if let Some(mark) = self.fetch_mark.take()
            && success
            && !self.updates.processing()
        {
            self.updates.confirm(mark);
        }
    }

    /// 一次只发一个请求。返回下次唤醒间隔，在途时由回包唤醒。
    pub fn poll(
        &mut self,
        now: Instant,
        web: bool,
        base: &str,
        queue: &Vm,
        tx: &Sender<data::Req>,
    ) -> Option<Duration> {
        if queue.monitoring_off || self.pending.is_some() {
            return None;
        }
        let busy = if web {
            !queue_settled_for_refresh(&queue.queue)
        } else {
            !queue.queue.rows.is_empty()
        };
        let delay = self.schedule.delay(now, busy, web);
        if !delay.is_zero() {
            return Some(delay);
        }
        self.schedule.sent(now, web);
        self.next_id = self.next_id.wrapping_add(1);
        let include_status = self.schedule.requested_status;
        let request = data::Req::QueuePoll {
            id: self.next_id,
            base: base.to_owned(),
            skip_pending: self.retired_base.as_deref() == Some(base),
            include_status,
        };
        if tx.send(request).is_ok() {
            self.pending = Some(Request {
                id: self.next_id,
                base: base.to_owned(),
                include_status,
            });
        } else {
            self.schedule.failed();
        }
        Some(self.schedule.delay(now, busy, web))
    }

    pub fn accept(
        &mut self,
        id: u64,
        base: &str,
        result: anyhow::Result<Poll>,
        queue: &mut Vm,
    ) -> Option<Accepted> {
        let request = self.pending.as_ref()?;
        if request.id != id || request.base != base || queue.monitoring_off {
            return None;
        }
        let include_status = request.include_status;
        self.pending = None;
        let mut poll = match result {
            Ok(poll) => poll,
            Err(error) => {
                self.schedule.failed();
                queue.error = Some(logs::error_chain(&error));
                return None;
            }
        };
        if poll.pending_unsupported {
            self.retired_base = Some(base.to_owned());
        }
        if include_status {
            self.updates
                .note_sources(&self.versions.observe(&poll.dbnums));
        } else {
            // Web 轻量轮询没问这两个端点，不能把未查询解释为清空。
            poll.health = queue.health.take();
            poll.dbnums = std::mem::take(&mut queue.dbnums);
        }
        let check_index = self.note_finished(&poll, &queue.project);
        if check_index && !include_status {
            self.refresh();
        }
        if queue.loaded && poll.pending_known && poll.pending.is_empty() {
            self.updates.note_units(
                queue
                    .pending
                    .iter()
                    .filter(|u| {
                        u.root_refno
                            .parse::<super::RefU64>()
                            .is_ok_and(|root| root.is_valid())
                    })
                    .count(),
            );
        }
        let settled = poll.pending_known
            && poll.pending.is_empty()
            && queue_settled_for_refresh(&poll.queue)
            && poll.tasks_error.is_none()
            && model_drains_idle(&poll.tasks, &queue.project);
        self.updates.set_processing(!settled);
        queue.adopt(poll);
        let mismatch = queue.identity_mismatch_line();
        let first = !self.mismatch_said;
        self.mismatch_said = mismatch.is_some();
        Some(Accepted {
            check_index,
            status_updated: include_status,
            mismatch: mismatch.filter(|_| first),
        })
    }

    /// 首份可比较的任务表只提示读取根层之后完成的批次，历史项也要登记去重。
    fn note_finished(&mut self, poll: &Poll, project: &str) -> bool {
        let Some(observed_at) = self.observed_at else {
            return false;
        };
        if poll.tasks_error.is_some() {
            return false;
        }
        let mut check_index = false;
        for task in &poll.tasks {
            if task.kind != task_queue::KIND_DATA_BATCH
                || !task.terminal()
                || !task_matches_project(&task.project, project)
                || !self.finished.insert(task.task_id.clone())
                || (!self.baselined && !finished_after(task.finished_at.as_deref(), observed_at))
            {
                continue;
            }
            check_index = true;
            if let Some(outcome) = &task.result {
                let count = outcome.refresh_units().len();
                if outcome.data_applied() || count != 0 {
                    self.updates.note_task(&task.task_id);
                    self.updates.note_units(count);
                }
            }
        }
        self.baselined = true;
        check_index
    }
}

fn task_matches_project(task_project: &str, project: &str) -> bool {
    task_project.is_empty() || project.is_empty() || task_project == project
}

fn finished_after(finished_at: Option<&str>, observed_at: DateTime<Utc>) -> bool {
    finished_at
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map_or(true, |finished| finished.with_timezone(&Utc) >= observed_at)
}

fn queue_settled_for_refresh(queue: &task_queue::QueueSnapshot) -> bool {
    queue.rows.is_empty() || (queue.paused && !queue.rows.iter().any(|row| row.state == "running"))
}

fn model_drains_idle(tasks: &[task_queue::TaskEntry], project: &str) -> bool {
    tasks.iter().all(|task| {
        task.kind != task_queue::KIND_MODEL_DRAIN
            || !task_matches_project(&task.project, project)
            || task.terminal()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use plant_ui::{
        model_update::{BatchResult, BatchStatus, Outcome, PendingModelUnit},
        task_queue::{DbnumStatus, Health, TaskEntry},
    };
    use std::sync::mpsc;

    fn send(state: &mut QueuePoll, vm: &Vm, base: &str, now: Instant) -> (u64, bool, bool) {
        let (tx, rx) = mpsc::channel();
        state.poll(now, true, base, vm, &tx).unwrap();
        let data::Req::QueuePoll {
            id,
            base: actual,
            skip_pending,
            include_status,
        } = rx.try_recv().unwrap()
        else {
            panic!("应只请求队列")
        };
        assert_eq!(actual, base);
        assert!(rx.try_recv().is_err());
        (id, skip_pending, include_status)
    }

    fn snapshot(version: i32) -> Poll {
        Poll {
            health: Some(Health {
                project: "P".into(),
                version: "v1".into(),
                ..Default::default()
            }),
            dbnums: vec![DbnumStatus {
                dbnum: 8000,
                db_type: "DESI".into(),
                file_latest_sesno: version,
                ..Default::default()
            }],
            pending_known: true,
            ..Default::default()
        }
    }

    fn batch(id: &str) -> TaskEntry {
        TaskEntry {
            task_id: id.into(),
            project: "P".into(),
            kind: task_queue::KIND_DATA_BATCH.into(),
            state: "succeeded".into(),
            result: Some(Outcome {
                batch: Some(BatchResult {
                    status: BatchStatus::Applied,
                    changed_elements: 1,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn light_poll_keeps_status_and_terminal_batch_requests_one_full_poll() {
        let mut state = QueuePoll::default();
        state.observe_tree(Some(Utc::now()));
        let mut vm = Vm::default();
        let now = Instant::now();
        let (id, skip, full) = send(&mut state, &vm, "A", now);
        assert!(full && !skip);
        let mut first = snapshot(4);
        first.pending_unsupported = true;
        state.accept(id, "A", Ok(first), &mut vm).unwrap();
        let later = now + Duration::from_secs(15);
        let (id, skip, full) = send(&mut state, &vm, "A", later);
        assert!(skip && !full);
        let light = Poll {
            tasks: vec![batch("t"), batch("t")],
            pending_known: true,
            pending_unsupported: true,
            ..Default::default()
        };
        let effect = state.accept(id, "A", Ok(light), &mut vm).unwrap();
        assert!(effect.check_index && !effect.status_updated);
        assert_eq!(vm.dbnums[0].file_latest_sesno, 4);
        assert_eq!(vm.health.as_ref().unwrap().version, "v1");
        assert_eq!(state.updates().task_ids(), ["t"]);
        state.begin_fetch();
        let (id, skip, full) = send(&mut state, &vm, "A", later);
        assert!(skip && full);
        let mut fresh = snapshot(5);
        fresh.tasks = vec![batch("t")];
        assert!(
            !state
                .accept(id, "A", Ok(fresh), &mut vm)
                .unwrap()
                .check_index
        );
        state.finish_fetch(true);
        assert!(state.updates().task_ids().is_empty());
        assert!(state.updates().notice().unwrap().contains("8000"));
        state.begin_fetch();
        state.finish_fetch(false);
        assert!(state.updates().notice().is_some());
        state.begin_fetch();
        state.finish_fetch(true);
        assert!(state.updates().notice().is_none());
    }

    #[test]
    fn stale_replies_never_complete_a_new_request_or_retire_another_endpoint() {
        let mut state = QueuePoll::default();
        let mut vm = Vm::default();
        let now = Instant::now();
        let (old, ..) = send(&mut state, &vm, "A", now);
        state.reset_endpoint(&mut vm);
        let (other, skip, ..) = send(&mut state, &vm, "B", now);
        assert!(!skip);
        state.reset_endpoint(&mut vm);
        let (new, ..) = send(&mut state, &vm, "A", now);
        for stale in [old, other] {
            let mut poll = snapshot(7);
            poll.pending_unsupported = true;
            assert!(state.accept(stale, "A", Ok(poll), &mut vm).is_none());
        }
        assert!(state.accept(new, "B", Ok(snapshot(8)), &mut vm).is_none());
        assert!(!vm.loaded);
        state.accept(new, "A", Ok(snapshot(9)), &mut vm).unwrap();
        assert_eq!(vm.dbnums[0].file_latest_sesno, 9);
        state.refresh();
        let (id, skip, ..) = send(&mut state, &vm, "A", now);
        assert!(!skip);
        state.monitoring_changed();
        vm.monitoring_off = true;
        assert!(state.accept(id, "A", Ok(snapshot(3)), &mut vm).is_none());
        assert!(
            state
                .poll(now, true, "A", &vm, &mpsc::channel().0)
                .is_none()
        );
        vm.monitoring_off = false;
        state.monitoring_changed();
        let (id, ..) = send(&mut state, &vm, "A", now);
        let mut retired = snapshot(10);
        retired.pending_unsupported = true;
        state.accept(id, "A", Ok(retired), &mut vm).unwrap();
        state.reset_endpoint(&mut vm);
        assert!(vm.dbnums.is_empty() && vm.health.is_none() && state.updates().notice().is_none());
        let (_, skip, full) = send(&mut state, &vm, "B", now);
        assert!(!skip && full);
    }

    #[test]
    fn acknowledged_batch_is_not_rediscovered_after_observing_the_tree_again() {
        let mut state = QueuePoll::default();
        state.observe_tree(Some(Utc::now()));
        let mut vm = Vm::default();
        for first in [true, false] {
            state.refresh();
            let (id, ..) = send(&mut state, &vm, "A", Instant::now());
            let mut poll = snapshot(1);
            poll.tasks = vec![batch("t-1"), batch("t-1")];
            let result = state.accept(id, "A", Ok(poll), &mut vm).unwrap();
            assert_eq!(result.check_index, first);
            if first {
                assert_eq!(state.updates().task_ids(), ["t-1"]);
                state.begin_fetch();
                state.finish_fetch(true);
                state.observe_tree(Some(Utc::now()));
            }
            assert!(state.updates().notice().is_none());
        }
    }

    #[test]
    fn switching_service_discards_its_fallback_project_but_keeps_the_connected_source() {
        let mut state = QueuePoll::default();
        let mut vm = Vm::default();
        let (id, ..) = send(&mut state, &vm, "A", Instant::now());
        state.accept(id, "A", Ok(snapshot(1)), &mut vm).unwrap();
        assert_eq!(vm.project, "P");
        state.reset_endpoint(&mut vm);
        assert!(vm.project.is_empty());
        let (id, ..) = send(&mut state, &vm, "B", Instant::now());
        let mut second = snapshot(2);
        second.health.as_mut().unwrap().project = "Q".into();
        state.accept(id, "B", Ok(second), &mut vm).unwrap();
        assert_eq!(vm.project, "Q");

        state.observe_tree(Some(Utc::now()));
        vm.project = "Local".into();
        vm.mdb = "Local MDB".into();
        vm.namespace = "local-ns".into();
        vm.design_dbnums = vec![8000];
        state.reset_endpoint(&mut vm);
        assert_eq!(vm.project, "Local");
        assert_eq!(vm.mdb, "Local MDB");
        assert_eq!(vm.namespace, "local-ns");
        assert_eq!(vm.design_dbnums, [8000]);
        state.observe_tree(None);
        state.reset_endpoint(&mut vm);
        assert!(vm.design_dbnums.is_empty());
    }

    #[test]
    fn failed_task_page_keeps_the_baseline_and_a_failed_request_preserves_the_snapshot() {
        let mut state = QueuePoll::default();
        state.observe_tree(Some(Utc.with_ymd_and_hms(2026, 7, 29, 3, 0, 0).unwrap()));
        let mut vm = Vm::default();
        let now = Instant::now();
        let (id, ..) = send(&mut state, &vm, "A", now);
        let mut poll = snapshot(9);
        poll.tasks_error = Some("超时".into());
        state.accept(id, "A", Ok(poll), &mut vm).unwrap();
        state.refresh();
        let (id, ..) = send(&mut state, &vm, "A", now);
        let mut poll = snapshot(9);
        let mut old = batch("old");
        old.finished_at = Some("2026-07-29T02:59:59Z".into());
        let mut other = batch("other");
        other.project = "Q".into();
        poll.tasks = vec![old, other, batch("new")];
        state.accept(id, "A", Ok(poll), &mut vm).unwrap();
        assert_eq!(state.updates().task_ids(), ["new"]);
        state.refresh();
        let (id, ..) = send(&mut state, &vm, "A", now);
        state.accept(id, "A", Err(anyhow::anyhow!("离线")), &mut vm);
        assert!(vm.error.as_ref().unwrap().contains("离线"));
        assert_eq!(vm.dbnums[0].file_latest_sesno, 9);
        assert!(send(&mut state, &vm, "A", now + Duration::from_secs(15)).2);
    }

    #[test]
    fn unknown_debt_does_not_settle_units_or_acknowledge_a_busy_fetch() {
        let mut state = QueuePoll::default();
        let mut vm = Vm::default();
        let mut accept = |state: &mut QueuePoll, poll: Poll| {
            state.refresh();
            let (id, ..) = send(state, &vm, "A", Instant::now());
            state.accept(id, "A", Ok(poll), &mut vm).unwrap();
        };
        let mut pending = snapshot(9);
        pending.pending.push(PendingModelUnit {
            root_refno: "24381/100677".into(),
            ..Default::default()
        });
        accept(&mut state, pending);
        let mut unknown = snapshot(10);
        unknown.pending_known = false;
        accept(&mut state, unknown);
        assert!(state.updates().processing());
        assert!(!state.updates().notice().unwrap().contains("交付单元"));
        state.begin_fetch();
        accept(&mut state, snapshot(10));
        state.finish_fetch(true);
        assert!(!state.updates().processing());
        let notice = state.updates().notice().unwrap();
        assert!(notice.contains("1 个交付单元") && notice.contains("8000"));
        accept(&mut state, snapshot(10));
        assert_eq!(state.updates().notice().unwrap(), notice);
    }

    #[test]
    fn identity_warning_follows_the_adopted_snapshot_once_per_encounter() {
        let mut state = QueuePoll::default();
        let mut vm = Vm::new(plant_ui::settings::ReadFaceKind::Store);
        vm.project = "P".into();
        vm.mdb = "MDB".into();
        vm.namespace = "ns".into();
        for (project, warn) in [("Q", true), ("Q", false), ("P", false), ("Q", true)] {
            state.refresh();
            let (id, ..) = send(&mut state, &vm, "A", Instant::now());
            let mut poll = snapshot(2);
            let health = poll.health.as_mut().unwrap();
            health.project = project.into();
            health.mdb = Some("MDB".into());
            health.namespace = Some("ns".into());
            assert_eq!(
                state
                    .accept(id, "A", Ok(poll), &mut vm)
                    .unwrap()
                    .mismatch
                    .is_some(),
                warn
            );
        }
    }

    #[test]
    fn initial_queue_snapshot_only_refreshes_current_project_work_after_the_data_snapshot() {
        let observed = Utc.with_ymd_and_hms(2026, 7, 29, 3, 0, 0).unwrap();
        assert!(!finished_after(Some("2026-07-29T02:59:59Z"), observed));
        assert!(finished_after(Some("2026-07-29T03:00:01Z"), observed));
        // 缺时间戳时宁可多刷一次，也不能静默漏掉已经完成的数据批次。
        assert!(finished_after(None, observed));

        assert!(task_matches_project(
            "AvevaMarineSample",
            "AvevaMarineSample"
        ));
        assert!(!task_matches_project("OtherProject", "AvevaMarineSample"));
        // 老服务没带项目字段时保留兼容口径：未知不等于别的项目。
        assert!(task_matches_project("", "AvevaMarineSample"));
    }
    #[test]
    fn paused_queue_with_only_queued_rows_does_not_block_refresh_barrier() {
        let mut snap = plant_ui::task_queue::QueueSnapshot {
            paused: false,
            rows: vec![plant_ui::task_queue::QueueRow {
                task_id: "q-1".into(),
                dbnum: 7999,
                state: "queued".into(),
                ..Default::default()
            }],
        };
        assert!(!super::queue_settled_for_refresh(&snap));

        snap.paused = true;
        assert!(super::queue_settled_for_refresh(&snap));

        snap.rows.push(plant_ui::task_queue::QueueRow {
            task_id: "r-1".into(),
            dbnum: 7999,
            state: "running".into(),
            ..Default::default()
        });
        assert!(!super::queue_settled_for_refresh(&snap));
    }
    #[test]
    fn a_running_model_drain_holds_the_ui_refresh_barrier_but_yielded_is_terminal() {
        let mut drain = plant_ui::task_queue::TaskEntry {
            task_id: "model-1".into(),
            kind: plant_ui::task_queue::KIND_MODEL_DRAIN.into(),
            state: "running".into(),
            project: "P".into(),
            ..Default::default()
        };
        assert!(!model_drains_idle(std::slice::from_ref(&drain), "P"));
        assert!(model_drains_idle(std::slice::from_ref(&drain), "OTHER"));
        drain.state = "yielded".into();
        assert!(model_drains_idle(&[drain], "P"));
    }
}
