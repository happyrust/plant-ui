//! 「PBS 树」面板的宿主一侧（plant3d-web「PBS」页签移植，ADR-0037；计划
//! `docs/plans/2026-11-26-pbs-tree-port-plannotator.md` 阶段二）：取数与缓存、等 refno 清单到齐再执行的动作、
//! 显隐 / 聚焦 / 隔离 / 加载落到既有的 `ModelAction` / `set_model_visible`、外部选中联动、重建中轮询与 `/health.pbs` 感知。
//! 状态机是 [`plant_ui::pbs_tree::PbsTreeModel`]（不做 IO）。
//!
//! `main.rs` 只留挂钩（字段、回包分派、命令分派、选中联动、帧末结算），这一组方法都在这里。

use std::collections::HashSet;

use egui;
use plant_ui::pbs_tree::{
    Fed, LARGE_LOAD_CONFIRM_THRESHOLD, PbsNodeId, PbsNodesResponse, PbsPathResponse,
    PbsRebuildAccepted, PbsRefnosResponse, PbsRootsStatus, PbsTargetEye, PbsTreeAction,
    PbsTreeModel, REBUILD_POLL_MS, RevealStep,
};
use plant_ui::room_tree::EyeState;
use plant_ui::settings::ReadFaceKind;
use plant_ui::task_queue::{PbsHealth, PbsReinitHealth};
use plant_ui::vm::{PbsTreeConfirmVm, PbsTreeDataVm, PbsTreeVm, RowVisibility, Selection};
use plant_ui::workbench::Pane;
use plant_ui::{Cmd, IsolateMatching, ModelAction};
use plant_ui_data::RefU64;
use web_time::{Duration, Instant};

use crate::pbs_api::PbsError;
use crate::{App, data};

const PBS_STORE_NOTE: &str = "PBS 树只在服务供数下有：它由 gen-model 服务端建好，库供数没有这一棵。设置 → 供数模式 切回「服务供数」即可";

/// 等 refno 清单到齐再做的动作（单节点或多选整批）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PbsDeferred {
    SetVisible {
        visible: bool,
        confirmed: bool,
    },
    Focus,
    Isolate,
    /// `frame` 是挂起那一刻记下的：期间用户又发起过别的取景意图，这条就只显示不取景。
    LoadModels {
        confirmed: bool,
        frame: bool,
    },
}

#[derive(Debug, Clone)]
struct Deferred {
    ids: Vec<PbsNodeId>,
    action: PbsDeferred,
}

/// 宿主手上关于 PBS 树的全部状态。
#[derive(Debug, Default)]
pub struct PbsHost {
    model: PbsTreeModel,
    /// 取数的帧号：刷新 / 重连 / 重建中的每一次问根都进一帧，晚到的旧回包丢。
    epoch: u64,
    /// 等 refno 清单的动作（显隐 / 聚焦 / 隔离 / 加载）。
    deferred: Vec<Deferred>,
    /// 显示 / 加载超过阈值时开着的确认框。
    confirm: Option<PbsTreeConfirmVm>,
    /// 待滚动的行，行真正在前台画出来了才收掉（同 `tree_reveal`）。
    reveal: Option<PbsNodeId>,
    /// 外部选中联动正在追的路（`ancestors` 回来的根 → 构件），逐层取到了就收掉。
    reveal_path: Option<Vec<PbsNodeId>>,
    /// 外部选中联动问 `ancestors` 问的是哪个构件：回包只认最近这一个。
    reveal_refno: Option<RefU64>,
    /// PBS 树最近一次已对齐或已发起定位的全局主选中：切页签回前台或首次拉根就绪时据此补做一次联动。
    synced_selection: Option<RefU64>,
    /// 「加载模型」落地后要取景的目标：全部目标的范围查询都回来了才 `FocusGroup`（同房间树）。
    frame: Option<Vec<RefU64>>,
    /// 树内点选正在写全局选中：`set_selection` 里的联动看到它就不再反过来展开。
    internal_selection: bool,
    /// 「重建中」上一次问根的时刻。
    last_poll: Option<Instant>,
    /// PBS 显示只读已生成的产物（ADR-0030）：这批目标范围查空时不触发默认重新生成。
    pub(crate) readonly_targets: HashSet<RefU64>,
    /// 当前缓存的树对应的服务端回执版本 `(started_at, finished_at)`：`/health.pbs` 变了就自动失效重取。
    tree_version: Option<(String, Option<String>)>,
    /// 树为空时从 `/health.pbs.reinit` 取出的上次失败原因说明。
    empty_reason: Option<String>,
    /// 最近一次重建存在悬空边、不可达构件或 `warnings` 时的提醒与完整悬停说明。
    health_note: Option<String>,
    health_hover: Option<String>,
    /// 重建进行中从 `/health.pbs.reinit` 拼出的当前阶段与已落定计数摘要。
    rebuilding_detail: Option<String>,
    /// 「确认重建 PBS 树」弹窗是否打开。
    rebuild_confirm: bool,
    /// 触发重建失败（如缺少配置表、非持久化模式）时的提示。
    rebuild_error: Option<String>,
}

impl App {
    /// 换接入点 / 重连 / 换服务地址：PBS 树整份丢掉，面板回到 Idle，下次画出来再拉；在途的回包凭帧号作废。
    pub(crate) fn pbs_tree_reset(&mut self) {
        self.pbs.model.clear();
        self.pbs.epoch = self.pbs.epoch.wrapping_add(1);
        self.pbs_tree_drop_pending();
        self.pbs.reveal = None;
        self.pbs.reveal_refno = None;
        self.pbs.synced_selection = None;
        self.pbs.last_poll = None;
        self.pbs.readonly_targets.clear();
        self.pbs.tree_version = None;
        self.pbs.empty_reason = None;
        self.pbs.health_note = None;
        self.pbs.health_hover = None;
        self.pbs.rebuilding_detail = None;
        self.pbs.rebuild_confirm = false;
        self.pbs.rebuild_error = None;
        self.vm.pbs_tree = PbsTreeVm::Idle;
    }

    /// 挂着的动作、确认框、在追的路与取景账全部作废（树整棵换了）。
    fn pbs_tree_drop_pending(&mut self) {
        if !self.pbs.deferred.is_empty() {
            let count = self.pbs.deferred.len();
            self.logs.warn(
                &mut self.vm.logs,
                format!("PBS 树：树整棵换了（刷新 / 重建 / 换接入点），挂着的 {count} 个动作作废"),
            );
        }
        self.pbs.deferred.clear();
        self.pbs.confirm = None;
        self.pbs.rebuild_confirm = false;
        self.pbs.reveal_path = None;
        self.pbs.frame = None;
    }

    /// 拉根。`force` = 刷新钮：丢掉全部缓存重来；否则在途 / 已就绪就不重发。库供数下不发请求，整面板一句注释
    /// （计划 D2）。重建中的轮询也走这里：状态留在「重建中」，不闪成加载态。
    fn pbs_tree_load(&mut self, force: bool) {
        if force {
            self.pbs.model.clear();
            self.pbs_tree_drop_pending();
            self.pbs.reveal = None;
            self.pbs.reveal_refno = None;
            self.pbs.synced_selection = None;
        } else if matches!(
            self.pbs.model.status,
            PbsRootsStatus::Loading | PbsRootsStatus::Ready
        ) {
            return;
        }
        self.pbs.epoch = self.pbs.epoch.wrapping_add(1);
        if self.read_face == ReadFaceKind::Store {
            self.pbs.model.set_unavailable(PBS_STORE_NOTE.to_owned());
            return;
        }
        if self.pbs.model.status != PbsRootsStatus::Rebuilding {
            self.pbs.model.begin_roots();
        }
        self.pbs.last_poll = Some(Instant::now());
        if self
            .bridge
            .req
            .send(data::Req::PbsRoots {
                epoch: self.pbs.epoch,
            })
            .is_err()
        {
            self.pbs.model.fail_roots("数据查询线程已停止".to_owned());
        }
    }

    pub(crate) fn pbs_tree_action(&mut self, action: PbsTreeAction) {
        match action {
            PbsTreeAction::Load => self.pbs_tree_load(false),
            PbsTreeAction::Refresh => self.pbs_tree_load(true),
            PbsTreeAction::SetFilter(text) => self.pbs.model.filter = text,
            PbsTreeAction::SetHideEmpty(hide) => self.pbs.model.hide_empty = hide,
            PbsTreeAction::ToggleExpand(id) => {
                if let Some(id) = self.pbs.model.toggle_expand(&id) {
                    self.pbs_tree_fetch_children(id);
                }
            }
            PbsTreeAction::Select { id, modifiers } => {
                let order: Vec<PbsNodeId> = match &self.vm.pbs_tree {
                    PbsTreeVm::Ready(data) => data.rows.iter().map(|row| row.id.clone()).collect(),
                    _ => Vec::new(),
                };
                let had_elements = !self.pbs.model.selected_refnos().is_empty();
                let clicked = self
                    .pbs
                    .model
                    .node(&id)
                    .filter(|node| node.is_element())
                    .and_then(|node| node.refno);
                let mut refnos = self.pbs.model.select(&id, modifiers, &order);
                if !refnos.is_empty() {
                    if let Some(clicked) = clicked
                        && let Some(pos) = refnos.iter().position(|refno| *refno == clicked)
                    {
                        let primary = refnos.remove(pos);
                        refnos.push(primary);
                    }
                    let mut selection = Selection::single(refnos[0]);
                    for refno in &refnos[1..] {
                        selection.toggle(*refno);
                    }
                    self.pbs.internal_selection = true;
                    self.set_selection(selection);
                    self.pbs.internal_selection = false;
                    self.pbs.synced_selection = self.vm.selection.primary();
                } else if had_elements && !self.pbs.model.has_selection() {
                    self.pbs.internal_selection = true;
                    self.set_selection(Selection::default());
                    self.pbs.internal_selection = false;
                    self.pbs.synced_selection = None;
                }
            }
            PbsTreeAction::SetVisible {
                ids,
                visible,
                confirmed,
            } => {
                self.pbs.confirm = None;
                self.pbs_tree_run(ids, PbsDeferred::SetVisible { visible, confirmed });
            }
            PbsTreeAction::Focus(ids) => {
                self.supersede_camera_intents();
                self.pbs_tree_run(ids, PbsDeferred::Focus);
            }
            PbsTreeAction::Isolate(ids) => self.pbs_tree_run(ids, PbsDeferred::Isolate),
            PbsTreeAction::LoadModels { ids, confirmed } => {
                self.pbs.confirm = None;
                self.supersede_camera_intents();
                self.pbs_tree_run(
                    ids,
                    PbsDeferred::LoadModels {
                        confirmed,
                        frame: true,
                    },
                );
            }
            PbsTreeAction::CancelConfirm => self.pbs.confirm = None,
            PbsTreeAction::RequestRebuild => {
                if self.read_face != ReadFaceKind::Service {
                    return;
                }
                self.pbs.rebuild_error = None;
                self.pbs.rebuild_confirm = true;
            }
            PbsTreeAction::CancelRebuild => {
                self.pbs.rebuild_confirm = false;
            }
            PbsTreeAction::ConfirmRebuild => {
                self.pbs.rebuild_confirm = false;
                self.pbs.rebuild_error = None;
                if self.read_face != ReadFaceKind::Service {
                    return;
                }
                if self
                    .bridge
                    .req
                    .send(data::Req::PbsRebuild {
                        epoch: self.pbs.epoch,
                    })
                    .is_err()
                {
                    self.pbs.rebuild_error = Some("数据查询线程已停止".to_owned());
                }
            }
        }
        self.rebuild_pbs_tree();
    }

    /// 取一层子节点。
    fn pbs_tree_fetch_children(&mut self, parent: PbsNodeId) {
        self.pbs.model.begin_children(&parent);
        if self
            .bridge
            .req
            .send(data::Req::PbsChildren {
                epoch: self.pbs.epoch,
                parent: parent.clone(),
            })
            .is_err()
        {
            self.pbs
                .model
                .fail_children(&parent, "数据查询线程已停止".to_owned());
        }
    }

    fn pbs_batch_label(&self, ids: &[PbsNodeId]) -> String {
        match ids {
            [only] => self.pbs.model.label_of(only),
            many => format!("已选 {} 个节点", many.len()),
        }
    }

    /// PBS 树上的动作要等各目标节点下的 refno 清单（计划 D7）：没问过就先问、挂着，全部回包落地时由
    /// `pbs_tree_settle_deferred` 结算；都已就绪就直接做。
    fn pbs_tree_run(&mut self, ids: Vec<PbsNodeId>, action: PbsDeferred) {
        let mut live_ids = Vec::with_capacity(ids.len());
        let mut seen = HashSet::new();
        for id in ids {
            if self.pbs.model.node(&id).is_some() && seen.insert(id.clone()) {
                live_ids.push(id);
            }
        }
        if live_ids.is_empty() {
            self.logs
                .warn(&mut self.vm.logs, "PBS 树：目标节点已不在树里，这一下不做");
            return;
        }
        if live_ids
            .iter()
            .all(|id| self.pbs.model.refnos_of(id).is_some())
        {
            self.pbs_tree_execute(live_ids, action);
            return;
        }
        for id in &live_ids {
            if self.pbs.model.refnos_of(id).is_none() && !self.pbs.model.refnos_loading.contains(id)
            {
                self.pbs.model.begin_refnos(id);
                if self
                    .bridge
                    .req
                    .send(data::Req::PbsRefnos {
                        epoch: self.pbs.epoch,
                        node: id.clone(),
                    })
                    .is_err()
                {
                    self.pbs
                        .model
                        .fail_refnos(id, "数据查询线程已停止".to_owned());
                    let label = self.pbs_batch_label(&live_ids);
                    self.logs.warn(
                        &mut self.vm.logs,
                        format!("PBS 树：{label} 上的动作作废——数据查询线程已停止"),
                    );
                    return;
                }
            }
        }
        self.pbs.deferred.push(Deferred {
            ids: live_ids,
            action,
        });
    }

    /// refno 清单回包落地后过一遍挂着的动作：全到了就做，还在路上的继续挂，任一失败就作废并说一声。
    fn pbs_tree_settle_deferred(&mut self) {
        let deferred = std::mem::take(&mut self.pbs.deferred);
        for entry in deferred {
            if entry
                .ids
                .iter()
                .all(|id| self.pbs.model.refnos_of(id).is_some())
            {
                self.pbs_tree_execute(entry.ids, entry.action);
            } else if entry
                .ids
                .iter()
                .any(|id| self.pbs.model.refnos_loading.contains(id))
            {
                self.pbs.deferred.push(entry);
            } else {
                let label = self.pbs_batch_label(&entry.ids);
                let reason = entry
                    .ids
                    .iter()
                    .find_map(|id| self.pbs.model.error_of(id))
                    .unwrap_or("构件清单没取回来")
                    .to_owned();
                self.logs.warn(
                    &mut self.vm.logs,
                    format!("PBS 树：{label} 上的动作作废——{reason}"),
                );
            }
        }
    }

    /// 把一组 PBS 目标连同它们已在 `model_scopes` 中解析出的几何叶子展开去重（供聚焦、隔离与隐藏覆盖深层几何）。
    fn pbs_expand_scene_models(&self, targets: &[RefU64]) -> Vec<RefU64> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for target in targets {
            if seen.insert(*target) {
                out.push(*target);
            }
            for model in self.tree.eyes.scopes.get(target).into_iter().flatten() {
                if seen.insert(*model) {
                    out.push(*model);
                }
            }
        }
        out
    }

    /// 隐藏方向只作用于已经装进场景、已有范围缓存或正在查询范围的目标，不为尚未加载的构件发网络查询。
    fn pbs_targets_to_hide(&self, scope_roots: &[RefU64], all_refnos: &[RefU64]) -> Vec<RefU64> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for candidate in scope_roots.iter().chain(all_refnos.iter()) {
            let active = self.tree.eyes.scopes.contains_key(candidate)
                || self.loaded_models.contains(candidate)
                || self.tree.eyes.querying.contains(candidate);
            if active && seen.insert(*candidate) {
                out.push(*candidate);
            }
        }
        out
    }

    /// 显示方向按顶层构件根（`scope_roots`）发 `set_model_visible`，并登记只读门禁（ADR-0030：不触发自动生成）。
    fn pbs_show_targets(&mut self, scope_roots: Vec<RefU64>) {
        for target in &scope_roots {
            if !self.tree.eyes.scopes.contains_key(target) {
                self.pbs.readonly_targets.insert(*target);
            }
        }
        self.set_model_visible(scope_roots, true);
    }

    /// 清单到齐之后真正执行：全部落到既有的 `ModelAction` / `set_model_visible` 上，没有第二套显隐路径。
    fn pbs_tree_execute(&mut self, ids: Vec<PbsNodeId>, action: PbsDeferred) {
        let label = self.pbs_batch_label(&ids);
        let mut all_refnos = Vec::new();
        let mut seen_all = HashSet::new();
        let mut scope_roots = Vec::new();
        let mut seen_roots = HashSet::new();
        for id in &ids {
            let refs = self.pbs.model.refnos_of(id).unwrap_or_default();
            let roots = self
                .pbs
                .model
                .scope_roots_of(id)
                .filter(|r| !r.is_empty())
                .unwrap_or_else(|| refs.clone());
            for r in refs {
                if seen_all.insert(r) {
                    all_refnos.push(r);
                }
            }
            for r in roots {
                if seen_roots.insert(r) {
                    scope_roots.push(r);
                }
            }
        }
        if all_refnos.is_empty() {
            self.logs
                .info(&mut self.vm.logs, format!("PBS 树：{label} 下没有构件"));
            return;
        }

        match action {
            PbsDeferred::SetVisible { visible, confirmed } => {
                if visible {
                    if !confirmed && all_refnos.len() > LARGE_LOAD_CONFIRM_THRESHOLD {
                        self.pbs.confirm = Some(PbsTreeConfirmVm {
                            ids,
                            label,
                            count: all_refnos.len(),
                            load: false,
                        });
                        return;
                    }
                    self.pbs_show_targets(scope_roots);
                } else {
                    let targets = self.pbs_targets_to_hide(&scope_roots, &all_refnos);
                    if !targets.is_empty() {
                        self.set_model_visible(targets, false);
                    }
                }
            }
            PbsDeferred::Isolate => {
                self.leave_room_view();
                let mut combined = scope_roots;
                combined.extend(all_refnos);
                let refnos = self.pbs_expand_scene_models(&combined);
                self.view3d_commands.push(Cmd::Model(ModelAction::Isolate {
                    refnos,
                    matching: IsolateMatching::RefnoOrOwner,
                }));
            }
            PbsDeferred::Focus => {
                let mut combined = scope_roots;
                combined.extend(all_refnos);
                let loaded: Vec<RefU64> = self
                    .pbs_expand_scene_models(&combined)
                    .into_iter()
                    .filter(|refno| self.loaded_models.contains(refno))
                    .collect();
                if loaded.is_empty() {
                    self.logs.info(
                        &mut self.vm.logs,
                        format!("PBS 树：{label} 下还没有已加载几何的构件，先「加载模型」再聚焦"),
                    );
                    return;
                }
                self.view3d_commands
                    .push(Cmd::Model(ModelAction::FocusGroup { refnos: loaded }));
            }
            PbsDeferred::LoadModels { confirmed, frame } => {
                if !confirmed && all_refnos.len() > LARGE_LOAD_CONFIRM_THRESHOLD {
                    self.pbs.confirm = Some(PbsTreeConfirmVm {
                        ids,
                        label,
                        count: all_refnos.len(),
                        load: true,
                    });
                    return;
                }
                self.logs.info(
                    &mut self.vm.logs,
                    format!("PBS 树：加载 {label} 下 {} 个构件的模型", all_refnos.len()),
                );
                if frame {
                    self.pbs.frame = Some(scope_roots.clone());
                }
                self.pbs_show_targets(scope_roots);
                self.pbs_tree_settle_frame();
            }
        }
    }

    /// 「加载模型」的取景：目标的范围查询都回来了才 `FocusGroup`（视口的包围盒来自范围回包）。
    /// 一个都没查出模型就不动相机，账一样销掉。
    pub(crate) fn pbs_tree_settle_frame(&mut self) {
        let Some(targets) = &self.pbs.frame else {
            return;
        };
        if targets
            .iter()
            .any(|target| self.tree.eyes.querying.contains(target))
        {
            return;
        }
        let targets = self.pbs.frame.take().unwrap_or_default();
        let refnos: Vec<RefU64> = self
            .pbs_expand_scene_models(&targets)
            .into_iter()
            .filter(|refno| self.loaded_models.contains(refno))
            .collect();
        if !refnos.is_empty() {
            self.view3d_commands
                .push(Cmd::Model(ModelAction::FocusGroup { refnos }));
        }
    }

    /// 别处发起了新的取景意图（`supersede_camera_intents`）：PBS 树挂着的取景全撤——只为取景而挂的聚焦整条丢掉，
    /// 挂着的「加载模型」只留显示。
    pub(crate) fn pbs_tree_supersede_camera(&mut self) {
        self.pbs.frame = None;
        self.pbs
            .deferred
            .retain(|deferred| deferred.action != PbsDeferred::Focus);
        for deferred in &mut self.pbs.deferred {
            if let PbsDeferred::LoadModels { frame, .. } = &mut deferred.action {
                *frame = false;
            }
        }
    }

    pub(crate) fn pbs_tree_on_roots(
        &mut self,
        epoch: u64,
        result: Result<PbsNodesResponse, PbsError>,
    ) {
        if epoch != self.pbs.epoch {
            return;
        }
        match result {
            Ok(response) => {
                if self.pbs.model.set_roots(response) == Fed::Rebuilding {
                    self.pbs_tree_drop_pending();
                } else if let Some(pbs) = self.queue.health.as_ref().and_then(|h| h.pbs.as_ref())
                    && let Some(reinit) = &pbs.reinit
                {
                    self.pbs.tree_version =
                        Some((reinit.started_at.clone(), reinit.finished_at.clone()));
                }
            }
            Err(error @ PbsError::Unsupported(_)) => {
                self.pbs.model.set_unavailable(error.to_string());
            }
            Err(error) => {
                let reason = error.to_string();
                self.logs.error(
                    &mut self.vm.logs,
                    "PBS 树：根取数失败",
                    &anyhow::Error::new(error),
                    None,
                );
                self.pbs.model.fail_roots(reason);
            }
        }
        self.pbs_tree_sync_active_selection();
        self.pbs_tree_continue_reveal();
        self.rebuild_pbs_tree();
    }

    pub(crate) fn pbs_tree_on_children(
        &mut self,
        epoch: u64,
        parent: PbsNodeId,
        result: Result<PbsNodesResponse, PbsError>,
    ) {
        if epoch != self.pbs.epoch {
            return;
        }
        match result {
            Ok(response) => {
                if self.pbs.model.set_children(&parent, response) == Fed::Rebuilding {
                    self.pbs_tree_drop_pending();
                }
            }
            Err(error) => {
                let message = error.to_string();
                let label = self.pbs.model.label_of(&parent);
                self.logs.warn(
                    &mut self.vm.logs,
                    format!("PBS 树：{label} 取子层失败——{message}"),
                );
                self.pbs.model.fail_children(&parent, message);
            }
        }
        self.pbs_tree_continue_reveal();
        self.rebuild_pbs_tree();
    }

    pub(crate) fn pbs_tree_on_ancestors(
        &mut self,
        epoch: u64,
        refno: RefU64,
        result: Result<PbsPathResponse, PbsError>,
    ) {
        if epoch != self.pbs.epoch || self.pbs.reveal_refno != Some(refno) {
            return;
        }
        self.pbs.reveal_refno = None;
        let slash = refno.to_slash_string();
        match result {
            Ok(response) if response.rebuilding => {
                self.pbs.model.enter_rebuilding();
                self.pbs_tree_drop_pending();
            }
            Ok(response) if response.path.is_empty() => {}
            Err(PbsError::NodeNotFound(_)) => {}
            Ok(response) if !response.complete => self.logs.info(
                &mut self.vm.logs,
                format!("PBS 树：{slash} 的祖先链回不到根，没法在树上定位"),
            ),
            Ok(response) => {
                self.pbs.reveal_path = Some(
                    response
                        .path
                        .iter()
                        .map(|node| PbsNodeId(node.id.clone()))
                        .collect(),
                );
                self.pbs_tree_continue_reveal();
            }
            Err(error) => self.logs.warn(
                &mut self.vm.logs,
                format!("PBS 树：问 {slash} 的祖先链失败——{error}"),
            ),
        }
        self.rebuild_pbs_tree();
    }

    pub(crate) fn pbs_tree_on_refnos(
        &mut self,
        epoch: u64,
        node: PbsNodeId,
        result: Result<PbsRefnosResponse, PbsError>,
    ) {
        if epoch != self.pbs.epoch {
            return;
        }
        match result {
            Ok(response) => {
                if self.pbs.model.set_refnos(&node, response) == Fed::Rebuilding {
                    self.pbs_tree_drop_pending();
                }
            }
            Err(error) => {
                let message = error.to_string();
                let label = self.pbs.model.label_of(&node);
                self.logs.warn(
                    &mut self.vm.logs,
                    format!("PBS 树：{label} 的构件清单取数失败——{message}"),
                );
                self.pbs.model.fail_refnos(&node, message);
            }
        }
        self.pbs_tree_settle_deferred();
        self.rebuild_pbs_tree();
    }

    /// 外部选中联动（计划 D6）：面板在前台且树已就绪，只要当前全局主选中与 PBS 已对齐的不一致，
    /// 就问服务端祖先链，沿路逐层展开并滚到可见。
    pub(crate) fn pbs_tree_follow_selection(&mut self, before: Option<RefU64>) {
        if self.pbs.internal_selection || before == self.vm.selection.primary() {
            return;
        }
        self.pbs_tree_sync_active_selection();
    }

    pub(crate) fn pbs_tree_sync_active_selection(&mut self) {
        if self.pbs.internal_selection
            || !self.state.is_pane_active(Pane::PbsTree)
            || !self.pbs.model.is_ready()
        {
            return;
        }
        let primary = self.vm.selection.primary();
        if primary == self.pbs.synced_selection {
            return;
        }
        self.pbs.synced_selection = primary;
        let Some(refno) = primary else {
            self.pbs.reveal_refno = None;
            self.pbs.reveal_path = None;
            return;
        };
        self.pbs.reveal_refno = Some(refno);
        self.pbs.reveal_path = None;
        if self
            .bridge
            .req
            .send(data::Req::PbsAncestors {
                epoch: self.pbs.epoch,
                refno,
            })
            .is_err()
        {
            self.pbs.reveal_refno = None;
        }
    }

    pub(crate) fn pbs_tree_on_rebuild(
        &mut self,
        epoch: u64,
        result: Result<PbsRebuildAccepted, PbsError>,
    ) {
        if epoch != self.pbs.epoch {
            return;
        }
        match result {
            Ok(accepted) => {
                self.pbs.rebuild_error = None;
                let stage = accepted.phase.as_deref().unwrap_or("clear");
                let label = PbsReinitHealth::stage_label(stage);
                self.pbs.rebuilding_detail = Some(format!(
                    "当前阶段：{label}（第 1/6 段）\n服务端先清后建，完成后自动取回；也可以点「重试」现在就问一次"
                ));
                self.pbs.model.enter_rebuilding();
                self.pbs_tree_drop_pending();
                self.pbs.synced_selection = None;
                self.pbs.last_poll = Some(Instant::now());
                self.logs.info(
                    &mut self.vm.logs,
                    "PBS 树：已触发服务端整树重建，完成后自动刷新",
                );
            }
            Err(PbsError::Service { ref code, .. }) if code == "updating" => {
                self.pbs.rebuild_error = None;
                self.pbs.model.enter_rebuilding();
                self.pbs_tree_drop_pending();
                self.pbs.synced_selection = None;
                self.pbs.last_poll = Some(Instant::now());
            }
            Err(error) => {
                let message = error.to_string();
                self.logs.warn(
                    &mut self.vm.logs,
                    format!("PBS 树：触发重建未成功——{message}"),
                );
                self.pbs.rebuild_error = Some(message);
            }
        }
        self.rebuild_pbs_tree();
    }

    /// 观察 `/api/v1/health` 里的 `pbs` 段：跨端触发重建时转入 `Rebuilding`，重建完成换代时自动清缓存重拉，
    /// 上次重建失败导致树空时透出失败阶段与原因，悬空边核对异常与 `warnings` 在顶部提示。
    pub(crate) fn pbs_tree_observe_health(&mut self, pbs: Option<&PbsHealth>) {
        let Some(pbs) = pbs else {
            return;
        };
        let next_reason = pbs.reinit.as_ref().and_then(|reinit| {
            if reinit.status != "failed" {
                return None;
            }
            let raw_stage = reinit
                .failed_stage
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(reinit.stage.as_str());
            let stage = PbsReinitHealth::stage_label(raw_stage);
            match reinit.error.as_deref().filter(|e| !e.is_empty()) {
                Some(err) => Some(format!("上次重建停在「{stage}」阶段：{err}")),
                None => Some(format!("上次重建停在「{stage}」阶段")),
            }
        });
        let (next_note, next_hover) = pbs
            .reinit
            .as_ref()
            .and_then(PbsReinitHealth::health_banner)
            .map_or((None, None), |(n, h)| (Some(n), Some(h)));
        let next_rebuilding_detail = if pbs.status == "running" {
            pbs.reinit
                .as_ref()
                .map(PbsReinitHealth::running_progress_detail)
        } else {
            None
        };
        let meta_changed = self.pbs.empty_reason != next_reason
            || self.pbs.health_note != next_note
            || self.pbs.health_hover != next_hover
            || self.pbs.rebuilding_detail != next_rebuilding_detail;
        self.pbs.empty_reason = next_reason;
        self.pbs.health_note = next_note;
        self.pbs.health_hover = next_hover;
        self.pbs.rebuilding_detail = next_rebuilding_detail;

        if pbs.status == "running" {
            if matches!(
                self.pbs.model.status,
                PbsRootsStatus::Ready | PbsRootsStatus::Failed(_)
            ) {
                self.pbs.model.enter_rebuilding();
                self.pbs_tree_drop_pending();
                self.pbs.synced_selection = None;
                self.rebuild_pbs_tree();
            } else if meta_changed && self.pbs.model.status == PbsRootsStatus::Rebuilding {
                self.rebuild_pbs_tree();
            }
            return;
        }

        let version = pbs
            .reinit
            .as_ref()
            .filter(|r| !r.started_at.is_empty())
            .map(|r| (r.started_at.clone(), r.finished_at.clone()));

        if self.pbs.model.status == PbsRootsStatus::Rebuilding {
            self.pbs.tree_version = version;
            if self.state.is_pane_active(Pane::PbsTree) {
                self.pbs_tree_load(false);
                self.rebuild_pbs_tree();
            } else {
                self.pbs_tree_reset();
            }
            return;
        }

        if self.pbs.model.is_ready() {
            if self.pbs.tree_version.is_none() {
                self.pbs.tree_version = version;
            } else if version.is_some() && self.pbs.tree_version != version {
                self.pbs.tree_version = version;
                if self.state.is_pane_active(Pane::PbsTree) {
                    self.pbs_tree_load(true);
                    self.rebuild_pbs_tree();
                } else {
                    self.pbs_tree_reset();
                }
                return;
            }
            if meta_changed {
                self.rebuild_pbs_tree();
            }
        }
    }

    /// 沿在追的路走一步：这一层没取就去取，取着就等，全到了就记下要滚到的行。
    fn pbs_tree_continue_reveal(&mut self) {
        let Some(path) = self.pbs.reveal_path.clone() else {
            return;
        };
        match self.pbs.model.reveal_step(&path) {
            RevealStep::NeedChildren(parent) => {
                self.pbs_tree_fetch_children(parent.clone());
                if self.pbs.model.error_of(&parent).is_some() {
                    self.pbs.reveal_path = None;
                }
            }
            RevealStep::Wait => {}
            RevealStep::Done(target) => {
                self.pbs.reveal_path = None;
                self.pbs.reveal = Some(target);
            }
            RevealStep::Lost => {
                self.pbs.reveal_path = None;
                self.logs.info(
                    &mut self.vm.logs,
                    "PBS 树：选中的构件在树上找不到了（树可能刷新或重建过）",
                );
            }
        }
    }

    /// 把状态机展平成绘制层的 `vm.pbs_tree`。行的 eye 与模型树同一份账：按 refno 读 View3d 的实际可见性与
    /// 在途方向（`TreeModel::visibility_for` / `pending_direction`），已查证无几何的空构件不拖累父节点。
    pub(crate) fn rebuild_pbs_tree(&mut self) {
        let next = match self.pbs.model.status.clone() {
            PbsRootsStatus::Idle => PbsTreeVm::Idle,
            PbsRootsStatus::Loading => PbsTreeVm::Loading,
            PbsRootsStatus::Rebuilding => PbsTreeVm::Rebuilding {
                detail: self.pbs.rebuilding_detail.clone(),
            },
            PbsRootsStatus::Unavailable(reason) => PbsTreeVm::Unavailable(reason),
            PbsRootsStatus::Failed(reason) => PbsTreeVm::Failed(reason),
            PbsRootsStatus::Ready => {
                let tree = &self.tree;
                let scopes = &self.tree.eyes.scopes;
                let scope_pending = &self.tree.eyes.querying;
                let eye = |refno: RefU64| {
                    let visibility = tree.visibility_for(refno, scopes);
                    let pending = tree.eyes.pending_direction.get(&refno).copied();
                    let empty_geometry = tree.eyes.unavailable.contains(&refno)
                        && !scopes.contains_key(&refno)
                        && !scope_pending.contains(&refno);
                    let has_hidden = scopes.get(&refno).is_some_and(|models| {
                        models.iter().any(|model| {
                            tree.eyes.actual
                                .get(model)
                                .is_some_and(|state| !state.nothing_rendered() && !state.visible)
                        })
                    });
                    let can_hide_directly = !empty_geometry
                        && !has_hidden
                        && matches!(visibility, RowVisibility::Shown | RowVisibility::Partial);
                    PbsTargetEye {
                        state: EyeState {
                            visibility,
                            pending,
                        },
                        empty_geometry,
                        can_hide_directly,
                    }
                };
                PbsTreeVm::Ready(PbsTreeDataVm {
                    rows: self.pbs.model.rows_with(&eye),
                    total_elements: self.pbs.model.total_elements(),
                    filter: self.pbs.model.filter.clone(),
                    hide_empty: self.pbs.model.hide_empty,
                    selected_ids: self.pbs.model.selected_ids().to_vec(),
                    errors: self.pbs.model.errors_vm(),
                    reveal: self.pbs.reveal.clone(),
                    confirm: self.pbs.confirm.clone(),
                    empty_reason: self.pbs.empty_reason.clone(),
                    health_note: self.pbs.health_note.clone(),
                    health_hover: self.pbs.health_hover.clone(),
                    rebuild_confirm: self.pbs.rebuild_confirm,
                    rebuild_error: self.pbs.rebuild_error.clone(),
                })
            }
        };
        self.vm.pbs_tree = next;
    }

    pub(crate) fn pbs_reveal_row_ready(&self) -> bool {
        let Some(id) = &self.pbs.reveal else {
            return false;
        };
        self.state.is_pane_active(Pane::PbsTree)
            && matches!(&self.vm.pbs_tree, PbsTreeVm::Ready(data) if data.rows.iter().any(|row| &row.id == id))
    }

    /// 每帧末尾结算 PBS 树的待滚动：面板在前台且目标行画出来了才把请求收掉，否则留到切回前台那帧再滚。
    pub(crate) fn settle_pbs_tree_reveal(&mut self) {
        if self.pbs_reveal_row_ready() {
            self.pbs.reveal = None;
            self.rebuild_pbs_tree();
        }
    }

    /// 每帧末尾同步切回前台时的外部选中，并在「重建中」时隔 5 秒轮询一次根。
    pub(crate) fn poll_pbs_tree(&mut self, ctx: &egui::Context) {
        if self.state.is_pane_active(Pane::PbsTree) && self.pbs.model.is_ready() {
            let before = self.pbs.synced_selection;
            self.pbs_tree_sync_active_selection();
            if self.pbs.synced_selection != before {
                self.rebuild_pbs_tree();
            }
        }
        if self.pbs.model.status != PbsRootsStatus::Rebuilding {
            return;
        }
        let every = Duration::from_millis(REBUILD_POLL_MS);
        ctx.request_repaint_after(every);
        if !self.state.is_pane_active(Pane::PbsTree)
            || self.pbs.last_poll.is_some_and(|at| at.elapsed() < every)
        {
            return;
        }
        self.pbs_tree_load(false);
        self.rebuild_pbs_tree();
    }
}
