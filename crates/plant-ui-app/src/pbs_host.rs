//! 「PBS 树」面板的宿主一侧（plant3d-web「PBS」页签移植，ADR-0036；计划
//! `docs/plans/2026-11-26-pbs-tree-port-plannotator.md` 阶段二）：取数与缓存、等 refno 清单到齐再执行的动作、
//! 显隐 / 聚焦 / 隔离 / 加载落到既有的 `ModelAction` / `set_model_visible`、外部选中联动、重建中轮询。
//! 状态机是 [`plant_ui::pbs_tree::PbsTreeModel`]（不做 IO）。
//!
//! `main.rs` 只留挂钩（字段、回包分派、命令分派、选中联动、帧末结算），这一组方法都在这里。

use std::collections::HashSet;

use eframe::egui;
use plant_ui::pbs_tree::{
    Fed, LARGE_LOAD_CONFIRM_THRESHOLD, PbsNodeId, PbsNodesResponse, PbsPathResponse,
    PbsRefnosResponse, PbsRootsStatus, PbsTreeAction, PbsTreeModel, REBUILD_POLL_MS, RevealStep,
};
use plant_ui::room_tree::EyeState;
use plant_ui::settings::ReadFaceKind;
use plant_ui::vm::{PbsTreeConfirmVm, PbsTreeDataVm, PbsTreeVm, Selection};
use plant_ui::workbench::Pane;
use plant_ui::{Cmd, IsolateMatching, ModelAction};
use plant_ui_data::RefU64;
use web_time::{Duration, Instant};

use crate::pbs_api::PbsError;
use crate::{App, data};

const PBS_STORE_NOTE: &str = "PBS 树只在服务供数下有：它由 gen-model 服务端建好，库供数没有这一棵。设置 → 供数模式 切回「服务供数」即可";

/// 等 refno 清单到齐再做的动作。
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
    id: PbsNodeId,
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
    /// 待滚动的行，行画出来了就收掉（同 `tree_reveal`）。
    reveal: Option<PbsNodeId>,
    /// 外部选中联动正在追的路（`ancestors` 回来的根 → 构件），逐层取到了就收掉。
    reveal_path: Option<Vec<PbsNodeId>>,
    /// 外部选中联动问 `ancestors` 问的是哪个构件：回包只认最近这一个。
    reveal_refno: Option<RefU64>,
    /// 「加载模型」落地后要取景的目标：全部目标的范围查询都回来了才 `FocusGroup`（同房间树）。
    frame: Option<Vec<RefU64>>,
    /// 树内点选正在写全局选中：`set_selection` 里的联动看到它就不再反过来展开。
    internal_selection: bool,
    /// 「重建中」上一次问根的时刻。
    last_poll: Option<Instant>,
}

impl App {
    /// 换接入点 / 重连：PBS 树整份丢掉，面板回到 Idle，下次画出来再拉；在途的回包凭帧号作废。
    pub(crate) fn pbs_tree_reset(&mut self) {
        self.pbs.model.clear();
        self.pbs.epoch = self.pbs.epoch.wrapping_add(1);
        self.pbs_tree_drop_pending();
        self.pbs.reveal = None;
        self.pbs.reveal_refno = None;
        self.pbs.last_poll = None;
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
            PbsTreeAction::ToggleExpand(id) => {
                if let Some(id) = self.pbs.model.toggle_expand(&id) {
                    self.pbs_tree_fetch_children(id);
                }
            }
            PbsTreeAction::Select { id, modifiers } => {
                // Shift 区间按此刻的可见行序算，那个序就是上一帧画出去的 rows。
                let order: Vec<PbsNodeId> = match &self.vm.pbs_tree {
                    PbsTreeVm::Ready(data) => data.rows.iter().map(|row| row.id.clone()).collect(),
                    _ => Vec::new(),
                };
                let clicked = self
                    .pbs
                    .model
                    .node(&id)
                    .filter(|node| node.is_element())
                    .and_then(|node| node.refno);
                let mut refnos = self.pbs.model.select(&id, modifiers, &order);
                // 只选了骨架 / 房间行：树内高亮，全局选中不动（同房间树）。
                if !refnos.is_empty() {
                    // 主选中 = 刚点的那一行，摆到末位让 `toggle` 把光标落到它身上。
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
                }
            }
            PbsTreeAction::SetVisible {
                id,
                visible,
                confirmed,
            } => {
                self.pbs.confirm = None;
                self.pbs_tree_run(id, PbsDeferred::SetVisible { visible, confirmed });
            }
            PbsTreeAction::Focus(id) => {
                // PBS 树上的聚焦也是一次取景意图：撤掉更早挂着的账，再挂这一次的。
                self.supersede_camera_intents();
                self.pbs_tree_run(id, PbsDeferred::Focus);
            }
            PbsTreeAction::Isolate(id) => self.pbs_tree_run(id, PbsDeferred::Isolate),
            PbsTreeAction::LoadModels { id, confirmed } => {
                self.pbs.confirm = None;
                // 「加载模型」落地后要取景，所以它也算取景意图。
                self.supersede_camera_intents();
                self.pbs_tree_run(
                    id,
                    PbsDeferred::LoadModels {
                        confirmed,
                        frame: true,
                    },
                );
            }
            PbsTreeAction::CancelConfirm => self.pbs.confirm = None,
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

    /// PBS 树上的动作要等节点下的 refno 清单（计划 D7）：没问过就先问、挂着，回包落地时由
    /// `pbs_tree_settle_deferred` 结算；问过了（或是没有子节点的构件）就直接做。
    fn pbs_tree_run(&mut self, id: PbsNodeId, action: PbsDeferred) {
        if self.pbs.model.refnos_of(&id).is_some() {
            self.pbs_tree_execute(id, action);
            return;
        }
        if self.pbs.model.node(&id).is_none() {
            self.logs.warn(
                &mut self.vm.logs,
                format!("PBS 树：{id} 已不在树里，这一下不做"),
            );
            return;
        }
        if !self.pbs.model.refnos_loading.contains(&id) {
            self.pbs.model.begin_refnos(&id);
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
                    .fail_refnos(&id, "数据查询线程已停止".to_owned());
                let label = self.pbs.model.label_of(&id);
                self.logs.warn(
                    &mut self.vm.logs,
                    format!("PBS 树：{label} 上的动作作废——数据查询线程已停止"),
                );
                return;
            }
        }
        self.pbs.deferred.push(Deferred { id, action });
    }

    /// refno 清单回包落地后过一遍挂着的动作：到了就做，还在路上的继续挂，失败了就作废并说一声。
    fn pbs_tree_settle_deferred(&mut self) {
        let deferred = std::mem::take(&mut self.pbs.deferred);
        for entry in deferred {
            if self.pbs.model.refnos_of(&entry.id).is_some() {
                self.pbs_tree_execute(entry.id, entry.action);
            } else if self.pbs.model.refnos_loading.contains(&entry.id) {
                self.pbs.deferred.push(entry);
            } else {
                let label = self.pbs.model.label_of(&entry.id);
                let reason = self
                    .pbs
                    .model
                    .error_of(&entry.id)
                    .unwrap_or("构件清单没取回来")
                    .to_owned();
                self.logs.warn(
                    &mut self.vm.logs,
                    format!("PBS 树：{label} 上的动作作废——{reason}"),
                );
            }
        }
    }

    /// 清单到齐之后真正执行：全部落到既有的 `ModelAction` / `set_model_visible` 上，没有第二套显隐路径。
    fn pbs_tree_execute(&mut self, id: PbsNodeId, action: PbsDeferred) {
        let label = self.pbs.model.label_of(&id);
        let refnos = self.pbs.model.refnos_of(&id).unwrap_or_default();
        if refnos.is_empty() {
            self.logs
                .info(&mut self.vm.logs, format!("PBS 树：{label} 下没有构件"));
            return;
        }
        match action {
            PbsDeferred::SetVisible { visible, confirmed } => {
                // 显示会把没装进场景的一并装进来：超过阈值先问（plant3d-web 同口径）；隐藏不问。
                if visible && !confirmed && refnos.len() > LARGE_LOAD_CONFIRM_THRESHOLD {
                    self.pbs.confirm = Some(PbsTreeConfirmVm {
                        id,
                        label,
                        count: refnos.len(),
                        load: false,
                    });
                    return;
                }
                self.set_model_visible(refnos, visible);
            }
            PbsDeferred::Isolate => {
                // 正在房间视图里就先摘徽章 / 撤房间体，隔离换成这一支（同房间树）。
                self.leave_room_view();
                self.view3d_commands.push(Cmd::Model(ModelAction::Isolate {
                    refnos,
                    matching: IsolateMatching::RefnoOrOwner,
                }));
            }
            PbsDeferred::Focus => {
                let loaded: Vec<RefU64> = refnos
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
                if !confirmed && refnos.len() > LARGE_LOAD_CONFIRM_THRESHOLD {
                    self.pbs.confirm = Some(PbsTreeConfirmVm {
                        id,
                        label,
                        count: refnos.len(),
                        load: true,
                    });
                    return;
                }
                self.logs.info(
                    &mut self.vm.logs,
                    format!("PBS 树：加载 {label} 下 {} 个构件的模型", refnos.len()),
                );
                // 只许写、不许清：`frame=false` 时 `frame` 里可能正躺着更新那次「加载模型」登记的账。
                if frame {
                    self.pbs.frame = Some(refnos.clone());
                }
                self.set_model_visible(refnos, true);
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
            .any(|target| self.model_scope_pending.contains(target))
        {
            return;
        }
        let targets = self.pbs.frame.take().unwrap_or_default();
        let mut refnos: Vec<RefU64> = Vec::new();
        let mut seen: HashSet<RefU64> = HashSet::new();
        for target in targets {
            for model in self.model_scopes.get(&target).into_iter().flatten() {
                if seen.insert(*model) {
                    refnos.push(*model);
                }
            }
        }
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
                }
            }
            // 老服务端没有这条路由：一句注释，不当故障。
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
            Ok(response) if response.path.is_empty() => self
                .logs
                .info(&mut self.vm.logs, format!("PBS 树：{slash} 不在 PBS 树里")),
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

    /// 外部选中联动（计划 D6）：别处选中了一个构件、面板在前台且树已就绪，就问服务端它的祖先链，回来沿路逐层展开。
    /// 树内自己点的不再反过来动。
    pub(crate) fn pbs_tree_follow_selection(&mut self, before: Option<RefU64>) {
        if self.pbs.internal_selection {
            return;
        }
        let primary = self.vm.selection.primary();
        let Some(refno) = primary else {
            return;
        };
        if before == primary
            || !self.state.is_pane_active(Pane::PbsTree)
            || !self.pbs.model.is_ready()
        {
            return;
        }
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
    /// 在途方向（`TreeModel::visibility_for` / `pending_direction`），其余行由状态机聚合。
    pub(crate) fn rebuild_pbs_tree(&mut self) {
        let next = match self.pbs.model.status.clone() {
            PbsRootsStatus::Idle => PbsTreeVm::Idle,
            PbsRootsStatus::Loading => PbsTreeVm::Loading,
            PbsRootsStatus::Rebuilding => PbsTreeVm::Rebuilding,
            PbsRootsStatus::Unavailable(reason) => PbsTreeVm::Unavailable(reason),
            PbsRootsStatus::Failed(reason) => PbsTreeVm::Failed(reason),
            PbsRootsStatus::Ready => {
                let tree = &self.tree;
                let scopes = &self.model_scopes;
                let eye = |refno: RefU64| EyeState {
                    visibility: tree.visibility_for(refno, scopes),
                    pending: tree.pending_direction.get(&refno).copied(),
                };
                PbsTreeVm::Ready(PbsTreeDataVm {
                    rows: self.pbs.model.rows(&eye),
                    total_elements: self.pbs.model.total_elements(),
                    filter: self.pbs.model.filter.clone(),
                    errors: self.pbs.model.errors_vm(),
                    reveal: self.pbs.reveal.clone(),
                    confirm: self.pbs.confirm.clone(),
                })
            }
        };
        self.vm.pbs_tree = next;
    }

    /// 每帧末尾结算 PBS 树的待滚动：行已经画出来了就把请求收掉，还没有就留着（同 `settle_tree_reveal`）。
    pub(crate) fn settle_pbs_tree_reveal(&mut self) {
        let Some(id) = &self.pbs.reveal else {
            return;
        };
        let shown = matches!(&self.vm.pbs_tree, PbsTreeVm::Ready(data) if data.rows.iter().any(|row| &row.id == id));
        if shown {
            self.pbs.reveal = None;
            self.rebuild_pbs_tree();
        }
    }

    /// 重建中轮询：面板在前台时隔 5 秒再问一次根（plant3d-web 同口径），重建完就自动取回。
    pub(crate) fn poll_pbs_tree(&mut self, ctx: &egui::Context) {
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
