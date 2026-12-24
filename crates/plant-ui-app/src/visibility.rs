use super::{RefU64, RowVisibility};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct VisibilityState {
    pub(super) actual: HashMap<RefU64, ModelVisibility>,
    pub(super) pending_direction: HashMap<RefU64, bool>,
    pub(super) pending_visibility: HashMap<RefU64, RowVisibility>,
    pub(super) unavailable: HashSet<RefU64>,
    pub(super) querying: HashSet<RefU64>,
    pub(super) waiting: HashSet<RefU64>,
    pub(super) scopes: HashMap<RefU64, Vec<RefU64>>,
}
impl VisibilityState {
    pub(super) fn row(
        &self,
        refno: RefU64,
        parents: &HashMap<RefU64, RefU64>,
        scopes: &HashMap<RefU64, Vec<RefU64>>,
    ) -> RowVisibility {
        let mut current = Some(refno);
        for _ in 0..=parents.len() {
            let Some(row) = current else {
                break;
            };
            if let Some(before) = self.pending_visibility.get(&row) {
                return *before;
            }
            if self.unavailable.contains(&row) {
                return RowVisibility::Unloaded;
            }
            if let Some(models) = scopes.get(&row) {
                return row_visibility(Some(models), &self.actual);
            }
            current = parents.get(&row).copied();
        }
        RowVisibility::Unloaded
    }
    pub(super) fn begin(&mut self, id: RefU64, visible: bool, previous: RowVisibility) {
        self.pending_visibility.entry(id).or_insert(previous);
        self.unavailable.remove(&id);
        self.pending_direction.insert(id, visible);
    }
    pub(super) fn clear_intent(&mut self, id: &RefU64) {
        self.pending_direction.remove(id);
        self.pending_visibility.remove(id);
    }
    pub(super) fn failed(&mut self, id: RefU64) {
        self.clear_intent(&id);
        self.unavailable.insert(id);
    }
    pub(super) fn receipt(
        &mut self,
        id: RefU64,
        visible: bool,
        mesh_loaded: usize,
        mesh_failed: usize,
    ) {
        self.actual.insert(
            id,
            ModelVisibility {
                visible,
                mesh_loaded,
                mesh_failed,
            },
        );
    }
    pub(super) fn settle(&mut self) {
        settle_pending_directions(
            &mut self.pending_direction,
            &mut self.pending_visibility,
            &self.scopes,
            &self.actual,
        );
    }
    pub(super) fn cancel_pending(&mut self) -> HashSet<RefU64> {
        let mut cancelled = std::mem::take(&mut self.querying);
        cancelled.extend(self.waiting.drain());
        for id in &cancelled {
            self.clear_intent(id);
        }
        cancelled
    }
    pub(super) fn forget(&mut self, id: &RefU64) {
        self.actual.remove(id);
        self.waiting.remove(id);
        self.clear_intent(id);
    }
    pub(super) fn retain_rows(&mut self, alive: &HashSet<RefU64>) {
        self.actual.retain(|k, _| alive.contains(k));
        self.pending_direction.retain(|k, _| alive.contains(k));
        self.pending_visibility.retain(|k, _| alive.contains(k));
        self.unavailable.retain(|k| alive.contains(k));
    }
    pub(super) fn snapshot(
        &self,
        loaded: &HashSet<RefU64>,
        scope_targets: &HashSet<RefU64>,
    ) -> super::ReloadSnapshot {
        super::reload_snapshot(loaded, &self.pending_direction, &self.actual, scope_targets)
    }
}
/// 一个模型的实际渲染结果，来自 View3d 的回执。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ModelVisibility {
    pub(super) visible: bool,
    pub(super) mesh_loaded: usize,
    pub(super) mesh_failed: usize,
}

impl ModelVisibility {
    /// 一个网格都没画出来——三维里等于没有它，eye 该退回「未加载」。
    pub(super) fn nothing_rendered(self) -> bool {
        self.mesh_loaded == 0
    }

    /// 画出来了，但有网格没成：看到的只是这个模型的一部分。
    pub(super) fn partly_rendered(self) -> bool {
        self.mesh_loaded > 0 && self.mesh_failed > 0
    }
}

pub(super) fn scope_has_failed_mesh(
    target: RefU64,
    scopes: &HashMap<RefU64, Vec<RefU64>>,
    actual: &HashMap<RefU64, ModelVisibility>,
) -> bool {
    scopes.get(&target).is_some_and(|members| {
        members
            .iter()
            .any(|id| actual.get(id).is_some_and(|state| state.mesh_failed > 0))
    })
}

/// 一行的 eye：把它那次显示解析出来的模型的实际状态聚合起来。
///
/// 几何行的范围就是它自己（`cache_model_scope` 给每个模型都记了一条自指），
/// 所以容器行与几何行走同一段代码，不用分两套。
fn row_visibility(
    models: Option<&Vec<RefU64>>,
    actual: &HashMap<RefU64, ModelVisibility>,
) -> RowVisibility {
    let Some(models) = models else {
        return RowVisibility::Unloaded;
    };
    let mut shown = 0usize;
    let mut hidden = 0usize;
    let mut unavailable = 0usize;
    let mut partial = false;
    for refno in models {
        match actual.get(refno) {
            Some(state) if !state.nothing_rendered() => {
                if state.visible {
                    shown += 1;
                    partial |= state.partly_rendered();
                } else {
                    hidden += 1;
                }
            }
            _ => unavailable += 1,
        }
    }
    if shown + hidden == 0 {
        RowVisibility::Unloaded
    } else if partial || unavailable > 0 || (shown > 0 && hidden > 0) {
        RowVisibility::Partial
    } else if shown > 0 {
        RowVisibility::Shown
    } else {
        RowVisibility::Hidden
    }
}

/// 点这一行眼睛该下什么方向。
///
/// 有待执行方向就反转**上一次指令**：图标这时候还停在旧样子，拿它反推会把
/// 「显示到一半再点一下」变成又一次显示。没有在途指令时才照实际状态推。
pub(super) fn next_click_visible(pending: Option<bool>, visibility: RowVisibility) -> bool {
    match pending {
        Some(direction) => !direction,
        None => visibility.on_click(),
    }
}

/// 待执行方向什么时候算落地：范围里每个模型的实际状态都到齐，且方向对上了。
///
/// 「一个网格都没画出来」也算到齐——那种模型永远对不上方向，再等就是死等。
pub(super) fn direction_settled(
    models: &[RefU64],
    want: bool,
    actual: &HashMap<RefU64, ModelVisibility>,
) -> bool {
    !models.is_empty()
        && models.iter().all(|refno| {
            actual
                .get(refno)
                .is_some_and(|state| state.visible == want || state.nothing_rendered())
        })
}

fn settle_pending_directions(
    pending: &mut HashMap<RefU64, bool>,
    previous: &mut HashMap<RefU64, RowVisibility>,
    scopes: &HashMap<RefU64, Vec<RefU64>>,
    actual: &HashMap<RefU64, ModelVisibility>,
) {
    pending.retain(|target, want| {
        // 范围还没查回来的继续挂着：这一次点击连往哪些模型下手都还不知道。
        scopes
            .get(target)
            .is_none_or(|models| !direction_settled(models, *want, actual))
    });
    previous.retain(|target, _| pending.contains_key(target));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id(n: u32) -> RefU64 {
        RefU64::from_two_nums(24384, n.into())
    }
    #[test]
    fn late_receipts_cannot_publish_the_opposite_intent() {
        let (root, a, b) = (id(1), id(2), id(3));
        let mut state = VisibilityState::default();
        state.scopes.insert(root, vec![a, b]);
        let parents = HashMap::new();
        state.begin(root, true, RowVisibility::Unloaded);
        state.receipt(a, true, 1, 0);
        state.settle();
        assert_eq!(
            state.row(root, &parents, &state.scopes),
            RowVisibility::Unloaded
        );
        state.begin(root, false, RowVisibility::Unloaded);
        state.receipt(b, true, 1, 0);
        state.settle();
        assert_eq!(
            state.row(root, &parents, &state.scopes),
            RowVisibility::Unloaded
        );
        state.receipt(a, false, 1, 0);
        state.receipt(b, false, 1, 0);
        state.settle();
        assert_eq!(
            state.row(root, &parents, &state.scopes),
            RowVisibility::Hidden
        );
    }
    #[test]
    fn cancel_and_failure_release_pending_rows() {
        let (root, child) = (id(1), id(2));
        let mut state = VisibilityState::default();
        let parents = HashMap::from([(child, root)]);
        state.scopes.insert(root, vec![root]);
        state.receipt(root, true, 1, 0);
        state.begin(child, false, RowVisibility::Shown);
        state.querying.insert(child);
        state.waiting.insert(root);
        let cancelled = state.cancel_pending();
        assert_eq!(cancelled, HashSet::from([child, root]));
        state.failed(child);
        assert_eq!(
            state.row(child, &parents, &state.scopes),
            RowVisibility::Unloaded
        );
        assert_eq!(
            state.row(root, &parents, &state.scopes),
            RowVisibility::Shown
        );
    }
}
