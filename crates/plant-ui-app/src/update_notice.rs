//! 后台发现的变化只汇成一条待取回提示，由手动「取回工作」确认。
use std::collections::{BTreeSet, HashSet};

/// 根层和模型各有一个串行通道。重连不能取消已发请求，旧回包仍按各自的顺序到达。
#[derive(Default)]
pub(super) struct FetchEpoch {
    epoch: u64,
    trees: std::collections::VecDeque<u64>,
    models: std::collections::VecDeque<u64>,
}

impl FetchEpoch {
    pub(super) fn reset(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub(super) fn sent_tree(&mut self) {
        self.trees.push_back(self.epoch);
    }
    pub(super) fn received_tree(&mut self) -> bool {
        self.trees.pop_front() == Some(self.epoch)
    }
    pub(super) fn sent_models(&mut self) {
        self.models.push_back(self.epoch);
    }
    pub(super) fn current_progress(&self) -> bool {
        self.models.front() == Some(&self.epoch)
    }
    pub(super) fn received_models(&mut self) -> bool {
        self.models.pop_front() == Some(self.epoch)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    Source(u32),
    Task { id: String, applied: bool },
    Applied,
    Units(usize),
}

#[derive(Default)]
pub(crate) struct PendingUpdates {
    next_seq: u64,
    entries: Vec<(u64, Change)>,
    seen_tasks: HashSet<String>,
    processing: bool,
}

impl PendingUpdates {
    fn push(&mut self, change: Change) {
        self.next_seq += 1;
        self.entries.push((self.next_seq, change));
    }

    pub(crate) fn note_sources(&mut self, dbnums: &[u32]) {
        for &dbnum in dbnums {
            self.entries.retain(|(_, c)| *c != Change::Source(dbnum));
            self.push(Change::Source(dbnum));
        }
    }

    /// 同一任务 ID 只记一次，确认之后回包再带回来也不再提示。
    pub(crate) fn note_task(&mut self, task_id: &str, applied: bool) {
        if self.seen_tasks.insert(task_id.to_owned()) {
            self.push(Change::Task {
                id: task_id.to_owned(),
                applied,
            });
        }
    }

    pub(crate) fn note_applied(&mut self) {
        self.push(Change::Applied);
    }

    pub(crate) fn note_units(&mut self, count: usize) {
        if count > 0 {
            self.push(Change::Units(count));
        }
    }

    pub(crate) fn set_processing(&mut self, processing: bool) {
        self.processing = processing;
    }

    /// 后台尚未静默且确有待取回变化时才算「处理中」。
    pub(crate) fn processing(&self) -> bool {
        self.processing && !self.entries.is_empty()
    }

    /// 手动取回开始时的序号；成功后只确认不大于它的变化。
    pub(crate) fn begin_fetch(&self) -> u64 {
        self.next_seq
    }

    pub(super) fn task_ids(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter_map(|(_, change)| match change {
                Change::Task { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn confirm(&mut self, mark: u64) {
        self.entries.retain(|(seq, _)| *seq > mark);
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn notice(&self) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let mut dbnums = BTreeSet::new();
        let mut tasks = Vec::new();
        let mut applied = false;
        let mut units = 0usize;
        for (_, change) in &self.entries {
            match change {
                Change::Source(dbnum) => {
                    dbnums.insert(*dbnum);
                }
                Change::Task { id, applied: a } => {
                    tasks.push(id.as_str());
                    applied |= *a;
                }
                Change::Applied => applied = true,
                Change::Units(n) => units += n,
            }
        }
        let mut reasons = Vec::new();
        if !dbnums.is_empty() {
            let list: Vec<String> = dbnums.iter().map(u32::to_string).collect();
            reasons.push(format!("库 {} 版本变化", list.join("、")));
        }
        if !tasks.is_empty() {
            reasons.push(format!(
                "{} 个数据批次完成（{}）",
                tasks.len(),
                tasks.join("、")
            ));
        } else if applied {
            reasons.push("数据批次已应用".to_owned());
        }
        if units > 0 {
            reasons.push(format!("{units} 个交付单元完成"));
        }
        Some(format!(
            "项目数据有变化，当前三维未更新：{}",
            reasons.join("；")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_discards_old_results_even_after_a_new_request() {
        let mut f = FetchEpoch::default();
        f.sent_models();
        f.reset();
        f.sent_tree();
        f.reset();
        f.sent_tree();
        assert!(!f.received_tree());
        assert!(f.received_tree());
        f.sent_models();
        assert!(!f.current_progress());
        assert!(!f.received_models());
        assert!(f.current_progress());
        assert!(f.received_models());
    }

    #[test]
    fn no_changes_means_no_notice() {
        let updates = PendingUpdates::default();
        assert_eq!(updates.notice(), None);
        assert!(!updates.processing());
    }

    #[test]
    fn same_task_repeated_is_recorded_once() {
        let mut updates = PendingUpdates::default();
        for _ in 0..11 {
            updates.note_task("t-1", true);
        }
        assert_eq!(updates.entries.len(), 1);
        assert_eq!(updates.task_ids(), ["t-1"]);
        let mark = updates.begin_fetch();
        updates.confirm(mark);
        assert!(updates.task_ids().is_empty());
        updates.note_task("t-1", true);
        assert_eq!(updates.notice(), None);
    }

    #[test]
    fn confirm_keeps_changes_noted_during_the_fetch() {
        let mut updates = PendingUpdates::default();
        updates.note_sources(&[8000]);
        let mark = updates.begin_fetch();
        updates.note_sources(&[7997]);
        updates.confirm(mark);
        let notice = updates.notice().unwrap();
        assert!(
            notice.contains("7997") && !notice.contains("8000"),
            "{notice}"
        );
    }

    #[test]
    fn failed_fetch_keeps_the_notice() {
        let mut updates = PendingUpdates::default();
        updates.note_sources(&[8000]);
        let _mark = updates.begin_fetch();
        assert!(updates.notice().is_some());
    }

    #[test]
    fn notice_merges_libraries_and_reasons() {
        let mut updates = PendingUpdates::default();
        updates.note_sources(&[8000, 7997]);
        updates.note_sources(&[8000]);
        updates.note_task("t-9", true);
        updates.note_units(2);
        let notice = updates.notice().unwrap();
        assert!(notice.starts_with("项目数据有变化，当前三维未更新"));
        assert!(notice.contains("库 7997、8000 版本变化"), "{notice}");
        assert!(
            notice.contains("t-9") && notice.contains("2 个交付单元"),
            "{notice}"
        );
    }

    #[test]
    fn processing_needs_pending_changes_and_reset_clears_all() {
        let mut updates = PendingUpdates::default();
        updates.set_processing(true);
        assert!(!updates.processing());
        updates.note_applied();
        assert!(updates.processing());
        updates.note_task("t-1", false);
        updates.reset();
        assert_eq!(updates.notice(), None);
        updates.note_task("t-1", false);
        assert!(updates.notice().is_some());
    }
}
