//! 续查只追加已经核对过的相邻保存，重复布局、重试和切换节点不能串页。
use super::{Cmd, NEXT, Ordering, Query, Report, Response, State, View, Vm, Window};
use serde::Deserialize;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub(super) struct SaveProgress {
    pub checked: usize,
    pub total: usize,
    pub groups: Vec<SaveGroup>,
    pub continuation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(super) struct SaveGroup {
    pub a: u32,
    pub b: u32,
    pub saved_at: Option<String>,
    pub offset: usize,
    pub len: usize,
    pub total: usize,
    pub added: usize,
    pub modified: usize,
    pub deleted: usize,
}

impl Report {
    pub(super) fn continuation(&self) -> Option<&str> {
        self.saves.as_ref()?.continuation.as_deref()
    }

    pub(super) fn valid_groups(&self) -> bool {
        let Some(s) = self.saves.as_ref() else {
            return self.view == View::Net;
        };
        let mut count = 0usize;
        let mut prev = None;
        for (i, group) in s.groups.iter().enumerate() {
            if group.a >= group.b
                || prev.is_some_and(|limit| group.b > limit)
                || (i != 0 && group.offset != 0)
                || (group.offset.saturating_add(group.len) < group.total
                    && (i + 1 != s.groups.len() || s.continuation.is_none()))
                || group.len == 0
                || group.offset.saturating_add(group.len) > group.total
                || group
                    .added
                    .saturating_add(group.modified)
                    .saturating_add(group.deleted)
                    != group.total
            {
                return false;
            }
            prev = Some(group.a);
            count = count.saturating_add(group.len);
        }
        self.next_cursor.is_none()
            && self.total == self.items.len()
            && self
                .added
                .saturating_add(self.deleted)
                .saturating_add(self.modified)
                == self.total
            && count == self.items.len()
            && s.checked <= s.total
            && (s.continuation.is_some() || s.checked == s.total)
    }

    pub(super) fn append_page(&mut self, mut next: Self) -> Result<(), String> {
        let bad = || "保存范围或明细已改变，请重新查询".to_owned();
        if !next.valid_groups()
            || self.a != next.a
            || self.b != next.b
            || self.dbnum != next.dbnum
            || self.root_refno != next.root_refno
            || self.name_contains != next.name_contains
            || self.noun != next.noun
            || self.change_type != next.change_type
            || self.by_name != next.by_name
            || self.by_unit != next.by_unit
            || self.roundoff_applied() != next.roundoff_applied()
        {
            return Err(bad());
        }
        let previous = self.saves.as_mut().ok_or_else(bad)?;
        let mut page = next.saves.take().ok_or_else(bad)?;
        if previous.total != page.total
            || previous.checked > page.checked
            || previous.continuation.is_none()
            || previous.continuation == page.continuation
        {
            return Err(bad());
        }
        let partial = previous.groups.last().is_some_and(|g| g.len < g.total);
        if partial {
            let last = previous.groups.last_mut().ok_or_else(bad)?;
            let first = page.groups.first().ok_or_else(bad)?;
            if (
                last.a,
                last.b,
                last.len,
                last.total,
                last.added,
                last.modified,
                last.deleted,
            ) != (
                first.a,
                first.b,
                first.offset,
                first.total,
                first.added,
                first.modified,
                first.deleted,
            ) {
                return Err(bad());
            }
            last.len += first.len;
            page.groups.remove(0);
        } else if page.groups.first().is_some_and(|g| {
            g.offset != 0 || previous.groups.last().is_some_and(|last| g.b > last.a)
        }) {
            return Err(bad());
        }
        previous.checked = page.checked;
        previous.continuation = page.continuation;
        previous.groups.append(&mut page.groups);
        self.items.append(&mut next.items);
        self.total = self.items.len();
        self.added += next.added;
        self.modified += next.modified;
        self.deleted += next.deleted;
        self.hidden_renumbered += next.hidden_renumbered;
        self.unassigned += next.unassigned;
        if let (Some(all), Some(part)) = (
            &mut self.hidden_coordinate_roundoff,
            next.hidden_coordinate_roundoff,
        ) {
            *all += part;
        }
        for warning in next.warnings {
            if !self.warnings.contains(&warning) {
                self.warnings.push(warning);
            }
        }
        Ok(())
    }
}

impl Response {
    pub fn start_query(&mut self, query: &Query) {
        let previous = if let Some(mark) = query.continuation.as_deref() {
            self.result
                .take()
                .and_then(Result::ok)
                .or_else(|| self.previous.take())
                .filter(|r| r.continuation() == Some(mark))
        } else {
            None
        };
        self.start(query.id);
        if query.continuation.is_some() && previous.is_none() {
            self.result = Some(Err("上一段查询已失效，请重新查询".to_owned()));
        }
        self.previous = previous;
    }

    pub fn cancel(&mut self, id: u64) {
        if id == self.id && self.result.is_none() {
            self.result = Some(self.previous.take().ok_or_else(|| "已取消查询".to_owned()));
        }
    }
}

impl State {
    pub(super) fn load_more(&mut self, vm: &Vm, r: &Report, cmds: &mut Vec<Cmd>) {
        let (Some((a, b)), Some(mark), Some(q)) =
            (r.a.zip(r.b), r.continuation(), &mut self.request)
        else {
            return;
        };
        q.window = Window::Pinned(a, b);
        q.continuation = Some(mark.to_owned());
        self.repeat_page(vm, cmds);
    }

    pub(super) fn repeat_page(&mut self, vm: &Vm, cmds: &mut Vec<Cmd>) {
        let Some(q) = &mut self.request else {
            return;
        };
        q.id = NEXT.fetch_add(1, Ordering::Relaxed) as u64;
        self.previous_response = Some(vm.increment.id);
        self.editing = false;
        self.error = None;
        cmds.push(Cmd::LoadIncrementView(q.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RefU64;

    fn sample(offset: usize, next: Option<&str>) -> Report {
        serde_json::from_value(serde_json::json!({
            "view":"saves","root_refno":"24384/10","name_contains":"PUMP",
            "dbnum":8000,"by_name":false,"by_unit":false,"a":3,"b":13,
            "sites":[],"total":1,"added":0,"deleted":0,"modified":1,
            "hidden_renumbered":0,"unassigned":0,"warnings":[],
            "items":[{"category":"modified","name":format!("PUMP-{offset}"),"noun":"EQUI",
                "new_refno":"24384/102","reasons":["尺寸改变"]}],
            "saves":{"checked":2,"total":2,"continuation":next,"groups":[
                {"a":3,"b":7,"saved_at":"2026-12-01T01:05:00Z","offset":offset,
                "len":1,"total":2,"added":0,"modified":2,"deleted":0}
            ]}
        }))
        .unwrap()
    }

    #[test]
    fn continued_save_retains_rows_across_cancel_retry_and_discards_stale_reply() {
        let mut vm = Vm::default();
        let mut state = State::default();
        state.open_node(RefU64::from_two_nums(24384, 10), "EQUI", "PUMP", Some(8000));
        state.view = View::Saves;
        state.name_contains = "PUMP".into();
        state.submit(&vm, None, 0, &mut vec![]);
        let q = state.request.clone().unwrap();
        let first = sample(0, Some("next"));
        assert!(q.matches(&first));
        vm.increment.start_query(&q);
        vm.increment.complete(q.id, Ok(first.clone()));
        let mut cmds = vec![];
        state.load_more(&vm, &first, &mut cmds);
        let [Cmd::LoadIncrementView(more)] = cmds.as_slice() else {
            panic!()
        };
        assert_eq!(more.window, Window::Pinned(3, 13));
        assert_eq!(more.continuation.as_deref(), Some("next"));
        vm.increment.start_query(more);
        vm.increment.cancel(more.id);
        vm.increment.complete(more.id, Ok(sample(1, None)));
        assert_eq!(vm.increment.result, Some(Ok(first.clone())));
        state.repeat_page(&vm, &mut vec![]);
        let retry = state.request.clone().unwrap();
        vm.increment.start_query(&retry);
        vm.increment.complete(retry.id, Err("超时".into()));
        assert_eq!(vm.increment.previous, Some(first.clone()));
        state.repeat_page(&vm, &mut vec![]);
        let good = state.request.clone().unwrap();
        vm.increment.start_query(&good);
        vm.increment.complete(retry.id, Err("迟到的响应".into()));
        vm.increment.complete(good.id, Ok(sample(1, None)));
        let merged = vm.increment.result.unwrap().unwrap();
        assert_eq!(
            (merged.total, merged.modified, merged.items.len()),
            (2, 2, 2)
        );
        let saves = merged.saves.unwrap();
        assert_eq!(saves.groups.len(), 1);
        assert_eq!(saves.groups[0].len, 2);
        assert_eq!(saves.continuation, None);
    }

    #[test]
    fn empty_segments_continue_until_a_match_then_wait_for_user() {
        let mut vm = Vm::default();
        let mut state = State::default();
        state.open_node(RefU64::from_two_nums(24384, 10), "EQUI", "PUMP", Some(8000));
        state.view = View::Saves;
        state.name_contains = "PUMP".into();
        let ctx = egui::Context::default();
        let mut paint = |vm: &Vm| {
            let mut cmds = Vec::new();
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                state.show(
                    ui,
                    &crate::style::tokens::Tokens::light(),
                    crate::style::tokens::Density::Standard,
                    vm,
                    &[],
                    None,
                    &mut cmds,
                );
            });
            out.textures_delta.clear();
            cmds
        };
        let initial = paint(&vm);
        let [Cmd::LoadIncrementView(q)] = initial.as_slice() else {
            panic!("{initial:?}")
        };
        vm.increment.start_query(q);
        let mut empty = sample(0, Some("earlier"));
        empty.items.clear();
        empty.total = 0;
        empty.modified = 0;
        let progress = empty.saves.as_mut().unwrap();
        progress.groups.clear();
        progress.checked = 1;
        assert!(q.matches(&empty));
        vm.increment.complete(q.id, Ok(empty.clone()));
        let second = paint(&vm);
        let [Cmd::LoadIncrementView(next)] = second.as_slice() else {
            panic!("{second:?}")
        };
        assert_eq!(next.window, Window::Pinned(3, 13));
        assert_eq!(next.continuation.as_deref(), Some("earlier"));
        vm.increment.start_query(next);
        assert!(paint(&vm).is_empty());
        vm.increment.complete(next.id, Ok(sample(0, Some("more"))));
        assert!(paint(&vm).is_empty());
        assert_eq!(
            vm.increment
                .result
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .items
                .len(),
            1
        );
    }

    #[test]
    fn invalid_continuations_leave_loaded_rows_untouched() {
        let first = sample(0, Some("next"));
        for mut bad in [sample(0, None), sample(1, Some("next")), sample(2, None)] {
            let mut original = first.clone();
            assert!(original.append_page(bad.clone()).is_err());
            assert_eq!(original, first);
            bad.items.clear();
            assert!(!bad.valid_groups());
        }
    }
}
