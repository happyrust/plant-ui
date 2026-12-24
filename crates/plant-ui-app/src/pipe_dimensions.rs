//! 管道尺寸只在对应分支的几何真正显示后上屏。查询与显隐仍由宿主的模型队列处理。
use super::{App, DimensionsVm, ModelVisibility, RefU64};
use plant_ui::ModelAction;
use plant_ui_view3d::View3d;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct PipeModel {
    pub(super) frame: bool,
    /// 只重试打开前就已失败的网格。新失败等待用户再次操作。
    retry: bool,
    /// 只记录由标注独占发起的查询，直到回包。关闭标注后也不能让迟到的空包触发自动生成。
    pub(super) queries: HashSet<RefU64>,
}

#[derive(Debug, PartialEq, Eq)]
enum State {
    Waiting,
    Missing,
    Failed,
    Hidden,
    Visible,
}

/// 标注尚在求解时也要响应隐藏。树未展开时，已加载范围或模型所属关系仍能识别成员。
pub(super) fn hide_affects_pipe(
    dimensions: &DimensionsVm,
    targets: &[RefU64],
    scopes: &HashMap<RefU64, Vec<RefU64>>,
    parents: &HashMap<RefU64, RefU64>,
    owners: &HashMap<RefU64, RefU64>,
) -> bool {
    let Some(branch) = dimensions.refno() else {
        return false;
    };
    let members = scopes.get(&branch);
    targets.iter().any(|&target| {
        super::dimension_affected(dimensions, target, parents, owners)
            || members.is_some_and(|ids| ids.contains(&target))
            || super::chain_hits_target(branch, target, &|id| {
                parents.get(&id).or_else(|| owners.get(&id)).copied()
            })
    })
}

fn model_state(
    models: &[RefU64],
    actual: &HashMap<RefU64, ModelVisibility>,
    mut segments: impl Iterator<Item = bool>,
) -> State {
    let mut rendered = false;
    // 整根 BRAN 的回执只表示至少一段可见。旧服务没有逐段身份，仍按整根判断。
    let mut hidden = !segments.all(|visible| visible);
    let mut failed = false;
    for id in models {
        let Some(state) = actual.get(id) else {
            return State::Waiting;
        };
        failed |= state.mesh_failed > 0;
        rendered |= state.mesh_loaded > 0;
        hidden |= state.mesh_loaded > 0 && !state.visible;
    }
    if failed {
        State::Failed
    } else if !rendered {
        State::Missing
    } else if hidden {
        State::Hidden
    } else {
        State::Visible
    }
}

fn combined_bounds(
    drawing: Option<[[f32; 3]; 2]>,
    models: impl Iterator<Item = [[f32; 3]; 2]>,
) -> Option<[[f32; 3]; 2]> {
    drawing.into_iter().chain(models).reduce(|[a, b], [c, d]| {
        [
            std::array::from_fn(|i| a[i].min(c[i])),
            std::array::from_fn(|i| b[i].max(d[i])),
        ]
    })
}

impl PipeModel {
    pub(super) fn waiting_for(dimensions: &DimensionsVm, branch: RefU64) -> bool {
        matches!(dimensions, DimensionsVm::WaitingForModel(data) if data.refno == branch)
    }
}

impl App {
    pub(super) fn load_pipe_model(&mut self, branch: RefU64) {
        self.pipe_model.retry = self.tree.eyes.scopes.get(&branch).is_some_and(|ids| {
            ids.iter().any(|id| {
                self.tree
                    .eyes.actual
                    .get(id)
                    .is_some_and(|state| state.mesh_failed > 0)
            })
        });
        if !self.tree.eyes.querying.contains(&branch)
            && (!self.scope_targets.contains(&branch)
                || self.tree.eyes.scopes.get(&branch).is_none_or(Vec::is_empty))
        {
            self.pipe_model.queries.insert(branch);
        }
        self.set_model_visibility(vec![branch], true);
    }

    pub(super) fn fail_pipe_model(&mut self, refno: RefU64, reason: &str) {
        // 几何失败会使在途的标注刷新失效，旧结果不能再作为可见底图。
        self.clear_pipe_dimensions();
        self.logs
            .warn(&mut self.vm.logs, format!("管道标注 {refno} · {reason}"));
        self.vm.dimensions = DimensionsVm::Failed {
            refno,
            message: reason.into(),
        };
    }

    pub(super) fn sync_pipe_dimensions(&mut self, view: &mut View3d, changed: bool) {
        let (data, waiting) = match &self.vm.dimensions {
            DimensionsVm::WaitingForModel(data) => (data, true),
            DimensionsVm::Ready(data) if changed && !data.drawing.records.is_empty() => {
                (data, false)
            }
            _ => return,
        };
        let branch = data.refno;
        if self.tree.eyes.querying.contains(&branch) {
            return;
        }
        let Some(models) = self.tree.eyes.scopes.get(&branch) else {
            self.fail_pipe_model(branch, "管道模型不可用，请检查连接后重试。");
            return;
        };
        if waiting && std::mem::take(&mut self.pipe_model.retry) {
            view.retry_model_meshes(models);
        }
        let segments = self
            .tube_visibility
            .get(&branch)
            .into_iter()
            .flat_map(|states| states.values().copied());
        match model_state(models, &self.tree.eyes.actual, segments) {
            State::Waiting => return,
            State::Hidden => self.clear_pipe_dimensions(),
            State::Failed if view.retrying_model_meshes(models) => return,
            State::Failed => {
                self.fail_pipe_model(branch, "管道网格加载失败或不完整，请检查网格资源后重试。")
            }
            State::Missing => {
                self.fail_pipe_model(branch, "分支没有可绘制的管道几何，请检查模型后重试。")
            }
            State::Visible if waiting => {
                if std::mem::take(&mut self.pipe_model.frame) {
                    let bounds = combined_bounds(
                        data.drawing.bounds_mm,
                        models.iter().filter_map(|&id| view.source_bounds_mm(id)),
                    );
                    if let Some([min_mm, max_mm]) = bounds {
                        view.model(ModelAction::FocusBounds { min_mm, max_mm });
                    }
                }
                self.vm.dimensions = DimensionsVm::Ready(data.clone());
            }
            State::Visible => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendered(visible: bool, loaded: usize, failed: usize) -> ModelVisibility {
        ModelVisibility {
            visible,
            mesh_loaded: loaded,
            mesh_failed: failed,
        }
    }

    #[test]
    fn only_a_fully_visible_branch_can_show_dimensions() {
        let ids = [RefU64(11), RefU64(12), RefU64(13)];
        let [tube, elbow, empty] = ids;
        let mut actual =
            HashMap::from([(tube, rendered(true, 2, 0)), (empty, rendered(false, 0, 0))]);
        let state = |actual: &HashMap<RefU64, ModelVisibility>| {
            model_state(&ids, actual, std::iter::empty())
        };
        assert_eq!(state(&actual), State::Waiting);
        actual.insert(elbow, rendered(true, 1, 1));
        assert_eq!(state(&actual), State::Failed);
        actual.insert(elbow, rendered(false, 1, 0));
        assert_eq!(state(&actual), State::Hidden);
        actual.insert(elbow, rendered(true, 1, 0));
        assert_eq!(state(&actual), State::Visible);
        assert_eq!(
            model_state(&[empty], &actual, std::iter::empty()),
            State::Missing
        );
        assert_eq!(
            model_state(&[], &actual, std::iter::empty()),
            State::Missing
        );
        actual.insert(tube, rendered(true, 0, 1));
        assert_eq!(state(&actual), State::Failed);
    }

    #[test]
    fn one_hidden_straight_segment_invalidates_a_visible_branch() {
        let branch = RefU64(11);
        let actual = HashMap::from([(branch, rendered(true, 2, 0))]);
        let state = |segments: [bool; 2]| model_state(&[branch], &actual, segments.into_iter());
        assert_eq!(state([true, false]), State::Hidden);
        assert_eq!(state([true, true]), State::Visible);
    }

    #[test]
    fn a_hide_during_solving_cancels_for_branch_member_or_ancestor_only() {
        let branch = RefU64(11);
        let [pipe, from_scope, from_tree, from_owner, other] = [12, 13, 14, 15, 16].map(RefU64);
        let scopes = HashMap::from([(branch, vec![from_scope])]);
        let parents = HashMap::from([(branch, pipe), (from_tree, branch)]);
        let owners = HashMap::from([(from_owner, branch), (other, pipe)]);
        let cancels = |target| {
            hide_affects_pipe(
                &DimensionsVm::Loading(branch),
                &[target],
                &scopes,
                &parents,
                &owners,
            )
        };
        for target in [branch, pipe, from_scope, from_tree, from_owner] {
            assert!(cancels(target));
        }
        assert!(!cancels(other));
    }

    #[test]
    fn reopening_without_a_validated_drawing_does_not_adopt_an_old_query() {
        let branch = RefU64(11);
        for vm in [
            DimensionsVm::Off,
            DimensionsVm::Loading(branch),
            DimensionsVm::Failed {
                refno: branch,
                message: "旧请求".into(),
            },
        ] {
            assert!(!PipeModel::waiting_for(&vm, branch));
        }
    }

    #[test]
    fn framing_includes_the_drawing_and_every_model_in_source_coordinates() {
        let drawing = [[-20., 3., 4.], [100., 9., 10.]];
        let models = [
            [[0., -8., -5.], [90., 10., 40.]],
            [[0., -6., -3.], [120., 7., 14.]],
        ];
        assert_eq!(
            combined_bounds(Some(drawing), models.into_iter()),
            Some([[-20., -8., -5.], [120., 10., 40.]])
        );
        assert_eq!(
            combined_bounds(None, std::iter::once(models[0])),
            Some(models[0])
        );
        assert_eq!(combined_bounds(None, std::iter::empty()), None);
    }
}
