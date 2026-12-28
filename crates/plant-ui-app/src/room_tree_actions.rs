//! 房间树动作（ADR-0033 D7）。按需取树，每项动作至多补一轮叶子。
//! 请求编号贯穿展开、补取与重试，刷新时撤销等待，编号不回退。
use super::{App, data, spatial_api::SpatialError};
use plant_ui::room_tree::{ExpandNeed, LeafSelector, RoomNodeId, RoomTreeModel, TreeResponse};
use plant_ui_data::RefU64;
use std::{collections::HashMap, sync::mpsc::Sender};

const LEAF_GROUP_CAP: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    SetVisible(bool),
    Focus,
    Isolate,
    LoadModels { confirmed: bool, frame: bool },
}

struct Pending {
    id: RoomNodeId,
    action: Action,
    // 开始时只等房间根。根到了才知道这一支还要补哪些组。
    waiting: Vec<RoomNodeId>,
}

#[derive(Debug, PartialEq, Eq)]
enum Effect {
    Execute(RoomNodeId, Action),
    Warn(String),
}

#[derive(Default)]
pub(super) struct Actions {
    serial: u64,
    roots: Option<u64>,
    counts: Option<u64>,
    requests: HashMap<u64, (RefU64, Option<LeafSelector>)>,
    pending: Vec<Pending>,
    locate: Option<Locate>,
    pub(super) locate_issue: Option<&'static str>,
}

struct Locate {
    target: RefU64,
    waiting: Option<RoomNodeId>,
}

impl Actions {
    fn next(&mut self) -> u64 {
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }

    pub fn reset(&mut self, tree: &mut RoomTreeModel) {
        tree.clear();
        self.roots = None;
        self.counts = None;
        self.requests.clear();
        self.pending.clear();
        self.cancel_locate();
    }

    pub fn begin_roots(&mut self, tree: &mut RoomTreeModel, tx: &Sender<data::Req>) {
        let epoch = self.next();
        self.roots = Some(epoch);
        self.counts = None;
        tree.begin_roots();
        if tx.send(data::Req::SpatialRooms { epoch }).is_err() {
            self.roots = None;
            tree.fail_roots("数据查询线程已停止".to_owned());
        }
    }

    pub fn accept_roots(&mut self, epoch: u64) -> bool {
        if self.roots.take_if(|pending| *pending == epoch).is_none() {
            return false;
        }
        self.counts = Some(epoch);
        true
    }

    pub fn accept_counts(&mut self, epoch: u64) -> bool {
        self.counts.take_if(|pending| *pending == epoch).is_some()
    }

    pub fn cancel_frame(&mut self) {
        self.pending.retain_mut(|entry| match &mut entry.action {
            Action::Focus => false,
            Action::LoadModels { frame, .. } => {
                *frame = false;
                true
            }
            _ => true,
        });
    }

    /// 展开和动作共用同一条取数路径。两个专业下同名的「其他构件」共用一次请求。
    fn ensure(
        &mut self,
        tree: &mut RoomTreeModel,
        tx: &Sender<data::Req>,
        need: ExpandNeed,
    ) -> Result<(), String> {
        let (room, id, only) = match need {
            ExpandNeed::Tree(room) if tree.needs_tree(room) => (room, RoomNodeId::Room(room), None),
            ExpandNeed::Tree(_) => return Ok(()),
            ExpandNeed::Leaves(id, selector) => {
                let Some(room) = id.room() else { return Ok(()) };
                if !tree.is_fetched(room) || tree.loading.contains(&id) {
                    return Ok(());
                }
                (room, id, Some(selector))
            }
        };
        let shared = only
            .as_ref()
            .is_some_and(|selector| tree.leaves_in_flight(room, selector));
        tree.clear_error(&id);
        tree.loading.insert(id.clone());
        if shared {
            return Ok(());
        }
        let epoch = self.next();
        if tx
            .send(data::Req::SpatialRoomTree {
                epoch,
                room,
                only: only.clone(),
            })
            .is_err()
        {
            tree.loading.remove(&id);
            return Err(fail(tree, id, "数据查询线程已停止"));
        }
        self.requests.insert(epoch, (room, only));
        Ok(())
    }

    fn run(
        &mut self,
        tree: &mut RoomTreeModel,
        tx: &Sender<data::Req>,
        id: RoomNodeId,
        action: Action,
    ) -> Option<Effect> {
        let room = id.room()?;
        tree.node(&id)?; // 刷新前的旧行
        if !tree.is_fetched(room) && !tree.is_empty_room(room) {
            if let Err(message) = self.ensure(tree, tx, ExpandNeed::Tree(room)) {
                return Some(Effect::Warn(message));
            }
            self.pending.push(Pending {
                id,
                action,
                waiting: vec![RoomNodeId::Room(room)],
            });
            return None;
        }
        let mut waiting = Vec::new();
        for (node, selector) in tree
            .pending_leaf_nodes_under(&id)
            .into_iter()
            .take(LEAF_GROUP_CAP)
        {
            if let Err(message) = self.ensure(tree, tx, ExpandNeed::Leaves(node.clone(), selector))
            {
                return Some(Effect::Warn(message));
            }
            waiting.push(node);
        }
        if waiting.is_empty() {
            return Some(Effect::Execute(id, action));
        }
        self.pending.push(Pending {
            id,
            action,
            waiting,
        });
        None
    }

    fn receive(
        &mut self,
        tree: &mut RoomTreeModel,
        tx: &Sender<data::Req>,
        epoch: u64,
        room: RefU64,
        only: Option<LeafSelector>,
        result: Result<TreeResponse, SpatialError>,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        if !self
            .requests
            .get(&epoch)
            .is_some_and(|(r, s)| *r == room && s == &only)
        {
            return effects;
        }
        self.requests.remove(&epoch);
        let ids = tree.loading_nodes_for(room, only.as_ref());
        if ids.is_empty() {
            return effects;
        }
        let outcome = match result {
            Ok(response) if only.is_none() => tree.set_tree(room, response),
            Ok(response) => tree.merge_leaves(room, response),
            Err(error) => Err(error.to_string()),
        };
        for id in &ids {
            tree.loading.remove(id);
            let reason = match &outcome {
                Err(reason) => reason.as_str(),
                Ok(()) if only.is_some() && !tree.node(id).is_some_and(|n| n.leaves_inline) => {
                    "响应里缺少这一组的构件"
                }
                Ok(()) => continue,
            };
            effects.push(Effect::Warn(fail(tree, id.clone(), reason)));
        }
        // 每个动作只等它自己登记的组。一组失败就终止依赖它的动作，重试不会复活旧动作。
        for mut entry in std::mem::take(&mut self.pending) {
            if entry
                .waiting
                .iter()
                .any(|id| ids.contains(id) && tree.error_of(id).is_some())
            {
                effects.push(Effect::Warn(
                    "房间树：所需数据未取齐，已取消这次操作".to_owned(),
                ));
                continue;
            }
            entry.waiting.retain(|id| !ids.contains(id));
            if !entry.waiting.is_empty() {
                self.pending.push(entry);
            } else if only.is_none() {
                effects.extend(self.run(tree, tx, entry.id, entry.action));
            } else {
                effects.push(Effect::Execute(entry.id, entry.action));
            }
        }
        effects
    }
}

fn fail(tree: &mut RoomTreeModel, id: RoomNodeId, reason: &str) -> String {
    let label = tree
        .node(&id)
        .map(|node| node.label.clone())
        .unwrap_or_else(|| format!("{id:?}"));
    tree.set_error(id, reason.to_owned());
    format!("房间树：{label} 取数失败——{reason}")
}

impl App {
    pub(super) fn reset_room_tree(&mut self) {
        self.reset_spatial();
        self.room_tree_actions.reset(&mut self.room_tree);
        let readonly = std::mem::take(&mut self.deployment_preview.readonly);
        self.deployment_preview.invalidate();
        self.deployment_preview = Default::default();
        self.deployment_preview.readonly = readonly;
        self.room_tree_confirm = None;
        self.room_tree_reveal = None;
        self.room_tree_reveal_room = None;
        self.room_tree_frame = None;
        self.vm.room_tree = plant_ui::vm::RoomTreeVm::Idle;
    }

    pub(super) fn expand_room_tree(&mut self, need: ExpandNeed) {
        if let Err(message) =
            self.room_tree_actions
                .ensure(&mut self.room_tree, &self.bridge.req, need)
        {
            self.logs.warn(&mut self.vm.logs, message);
        }
    }

    pub(super) fn run_room_tree_action(&mut self, id: RoomNodeId, action: Action) {
        if let Some(effect) =
            self.room_tree_actions
                .run(&mut self.room_tree, &self.bridge.req, id, action)
        {
            self.apply_room_tree_effect(effect);
        }
    }

    pub(super) fn receive_room_tree(
        &mut self,
        epoch: u64,
        room: RefU64,
        only: Option<LeafSelector>,
        result: Result<TreeResponse, SpatialError>,
    ) {
        for effect in self.room_tree_actions.receive(
            &mut self.room_tree,
            &self.bridge.req,
            epoch,
            room,
            only,
            result,
        ) {
            self.apply_room_tree_effect(effect);
        }
        self.resume_room_location();
        self.rebuild_room_tree();
    }

    fn apply_room_tree_effect(&mut self, effect: Effect) {
        match effect {
            Effect::Execute(id, action) => self.execute_room_tree_action(id, action),
            Effect::Warn(message) => self.logs.warn(&mut self.vm.logs, message),
        }
    }
}

impl Actions {
    pub(super) fn locating(&self) -> bool {
        self.locate.is_some()
    }

    pub(super) fn cancel_locate(&mut self) -> bool {
        let pending = self.locate.take().is_some();
        self.locate_issue.take().is_some() || pending
    }

    fn start_locate(&mut self, target: RefU64) {
        self.locate_issue = None;
        self.locate = Some(Locate {
            target,
            waiting: None,
        });
    }

    // 先查本地。冷树只取归属候选房，逐次补一组叶子，复用手工展开中的请求。
    fn locate_step(
        &mut self,
        tree: &mut RoomTreeModel,
        tx: &Sender<data::Req>,
        primary: Option<RefU64>,
        rooms: &plant_ui::vm::RoomVm,
        noun: Option<&str>,
    ) -> Result<Option<RoomNodeId>, &'static str> {
        use plant_ui::vm::RoomVm;
        let Some(job) = self.locate.take() else {
            return Ok(None);
        };
        let target = job.target;
        if primary != Some(target) {
            return Ok(None);
        }
        if let Some(hit) = tree.reveal_selection(target) {
            return Ok(Some(hit));
        }
        if let Some(ref id) = job.waiting {
            if tree.loading.contains(id) {
                self.locate = Some(job);
                return Ok(None);
            }
            if tree.error_of(id).is_some() {
                return Err("房间分支加载失败，点击重试");
            }
        }
        let relations = match rooms {
            RoomVm::Loading(_) => {
                self.locate = Some(job);
                return Ok(None);
            }
            RoomVm::Ready(data) if data.refno == target => &data.relations,
            RoomVm::Pending { refno, partial, .. } if *refno == target => partial,
            _ => return Err("暂时无法查询所属房间，点击重试"),
        };
        for rel in relations {
            let Some(room) = rel.room else { continue };
            if tree.root(room).is_none() || tree.is_empty_room(room) {
                continue;
            }
            let root = RoomNodeId::Room(room);
            let (waiting, need) = if !tree.is_fetched(room) {
                (root, ExpandNeed::Tree(room))
            } else {
                let next =
                    tree.pending_leaf_nodes_under(&root)
                        .into_iter()
                        .min_by_key(|(_, selector)| match selector {
                            LeafSelector::Unit(unit) if Some(*unit) == rel.holder => 0,
                            LeafSelector::OtherNoun(n)
                                if noun.is_some_and(|v| n.eq_ignore_ascii_case(v)) =>
                            {
                                0
                            }
                            LeafSelector::Unit(_) => 1,
                            _ => 2,
                        });
                let Some((id, selector)) = next else { continue };
                (id.clone(), ExpandNeed::Leaves(id, selector))
            };
            self.ensure(tree, tx, need)
                .map_err(|_| "房间分支请求失败，点击重试")?;
            self.locate = Some(Locate {
                target,
                waiting: Some(waiting),
            });
            return Ok(None);
        }
        Err(if matches!(rooms, RoomVm::Pending { .. }) {
            "房间归属尚未就绪，稍后重试"
        } else {
            "房间树中未找到此构件，点击重试"
        })
    }
}

impl App {
    pub(super) fn locate_room_selection(&mut self) {
        let Some(target) = self.vm.selection.primary() else {
            return;
        };
        self.room_tree_reveal = None;
        let retry = self.room_tree_actions.locate_issue.is_some();
        self.room_tree_actions.start_locate(target);
        if !matches!(&self.vm.rooms, plant_ui::vm::RoomVm::Loading(_))
            && (retry
                || !matches!(&self.vm.rooms, plant_ui::vm::RoomVm::Ready(data) if data.refno == target))
        {
            self.ask_rooms(target);
        }
        self.resume_room_location();
    }

    pub(super) fn resume_room_location(&mut self) {
        match self.room_tree_actions.locate_step(
            &mut self.room_tree,
            &self.bridge.req,
            self.vm.selection.primary(),
            &self.vm.rooms,
            self.vm.selection_noun.as_deref(),
        ) {
            Ok(Some(id)) => {
                if let RoomNodeId::Room(room) = &id {
                    self.expand_room_tree(ExpandNeed::Tree(*room));
                }
                self.room_tree_reveal = Some(id);
            }
            Ok(None) => {}
            Err(issue) => {
                self.room_tree_actions.locate_issue = Some(issue);
                self.logs.warn(&mut self.vm.logs, issue);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::mpsc::{self, Receiver};

    fn room() -> RefU64 {
        RefU64::from_two_nums(9001, 1)
    }

    fn root() -> RoomNodeId {
        RoomNodeId::Room(room())
    }

    fn pane(spec: i64) -> RoomNodeId {
        RoomNodeId::OtherNoun {
            room: room(),
            spec,
            noun: "PANE".into(),
        }
    }

    fn model() -> RoomTreeModel {
        let mut model = RoomTreeModel::default();
        model.set_roots(
            serde_json::from_value(json!({
                "status":"ready", "rooms":[{"refno":"9001_1","room_num":"R1","panel_count":2}]
            }))
            .unwrap(),
        );
        model
    }

    // 两个专业的同名组在一次 other_noun=PANE 里返回。
    fn panes(filled: &[i64]) -> TreeResponse {
        let specs: Vec<_> = [5, 6]
            .into_iter()
            .map(|spec| {
                let mut group = json!({"noun":"PANE","min_distance":1.,"count":1});
                if filled.contains(&spec) {
                    group["elements"] =
                        json!([{"noun":"PANE","distance":1.,"refno":format!("9001_{spec}")}]);
                }
                json!({"spec_value":spec,"count":1,"others":{"count":1,"by_noun":[group]}})
            })
            .collect();
        serde_json::from_value(json!({"leaves_inline":false,
            "rooms":[{"refno":"9001_1","room_num":"R1","count":2,"specs":specs}]}))
        .unwrap()
    }

    fn request(rx: &Receiver<data::Req>, expected: Option<LeafSelector>) -> u64 {
        let data::Req::SpatialRoomTree {
            epoch,
            room: r,
            only,
        } = rx.try_recv().unwrap()
        else {
            panic!("应请求指定房间的树或叶子")
        };
        assert_eq!(r, room());
        assert_eq!(only, expected);
        epoch
    }

    fn selector() -> Option<LeafSelector> {
        Some(LeafSelector::OtherNoun("PANE".into()))
    }

    #[test]
    fn locate_waits_for_membership_then_expands_a_lazy_path_without_a_scene_action() {
        use plant_ui::vm::{RoomRelationVm, RoomVm, RoomsDataVm};
        let target = RefU64::from_two_nums(9001, 6);
        let (tx, rx) = mpsc::channel();
        let mut tree = model();
        let mut actions = Actions::default();
        let settled = RoomVm::Ready(RoomsDataVm {
            refno: target,
            relations: vec![RoomRelationVm {
                room: Some(room()),
                room_num: "R1".into(),
                room_code: None,
                panel: None,
                holder: None,
                assignment_status: None,
                inside_count: None,
                center_dist: None,
                via_member: false,
            }],
        });
        actions.start_locate(target);
        let step = |actions: &mut Actions, tree: &mut RoomTreeModel, rooms: &RoomVm| {
            actions
                .locate_step(tree, &tx, Some(target), rooms, Some("PANE"))
                .unwrap()
        };
        assert_eq!(step(&mut actions, &mut tree, &RoomVm::Loading(None)), None);
        assert!(rx.try_recv().is_err());
        assert_eq!(step(&mut actions, &mut tree, &settled), None);
        let epoch = request(&rx, None);
        assert_eq!(step(&mut actions, &mut tree, &settled), None);
        assert!(rx.try_recv().is_err());
        assert!(
            actions
                .receive(&mut tree, &tx, epoch, room(), None, Ok(panes(&[])))
                .is_empty()
        );
        assert_eq!(step(&mut actions, &mut tree, &settled), None);
        let epoch = request(&rx, selector());
        assert!(
            actions
                .receive(
                    &mut tree,
                    &tx,
                    epoch,
                    room(),
                    selector(),
                    Ok(panes(&[5, 6]))
                )
                .is_empty()
        );
        let hit = step(&mut actions, &mut tree, &settled).unwrap();
        assert_eq!(tree.selected_refnos(), [target]);
        assert!(
            tree.ancestors(&hit)
                .iter()
                .all(|id| tree.expanded.contains(id))
        );
        assert!(!actions.locating() && rx.try_recv().is_err());
    }

    #[test]
    fn locate_does_not_follow_a_stale_selection_or_survive_refresh() {
        use plant_ui::vm::RoomVm;
        let (tx, rx) = mpsc::channel();
        let mut tree = model();
        let mut actions = Actions::default();
        actions.start_locate(room());
        assert_eq!(
            actions.locate_step(&mut tree, &tx, None, &RoomVm::Uninit, None),
            Ok(None)
        );
        assert!(!actions.locating() && tree.selected().is_empty());
        actions.start_locate(room());
        actions.reset(&mut tree);
        assert!(!actions.locating() && rx.try_recv().is_err());
    }

    #[test]
    fn isolate_fetches_a_collapsed_tree_then_both_pane_groups_exactly_once() {
        let (tx, rx) = mpsc::channel();
        let mut tree = model();
        let mut actions = Actions::default();
        assert_eq!(actions.run(&mut tree, &tx, root(), Action::Isolate), None);
        actions
            .ensure(&mut tree, &tx, ExpandNeed::Tree(room()))
            .unwrap();
        let id = request(&rx, None);
        assert!(rx.try_recv().is_err());
        assert!(
            actions
                .receive(&mut tree, &tx, id, room(), None, Ok(panes(&[])))
                .is_empty()
        );
        let leaf = request(&rx, selector());
        assert_eq!(
            tree.loading_nodes_for(room(), selector().as_ref()),
            [pane(5), pane(6)]
        );
        assert!(rx.try_recv().is_err());
        assert!(
            actions
                .receive(&mut tree, &tx, id, room(), None, Ok(panes(&[5, 6])))
                .is_empty()
        );
        assert!(tree.refnos_under(&root()).is_empty());
        assert_eq!(
            actions.receive(&mut tree, &tx, leaf, room(), selector(), Ok(panes(&[5, 6]))),
            [Effect::Execute(root(), Action::Isolate)]
        );
        assert_eq!(
            tree.scene_refnos_under(&root()),
            [
                RefU64::from_two_nums(9001, 5),
                RefU64::from_two_nums(9001, 6)
            ]
        );
        assert!(
            actions
                .receive(
                    &mut tree,
                    &tx,
                    leaf,
                    room(),
                    selector(),
                    Err(SpatialError::Unreachable("重复".into()))
                )
                .is_empty()
        );
        assert!(tree.errors_vm().is_empty() && tree.loading.is_empty() && rx.try_recv().is_err());
    }

    #[test]
    fn missing_group_aborts_only_dependent_actions_and_a_retry_has_its_own_id() {
        let (tx, rx) = mpsc::channel();
        let mut tree = model();
        tree.set_tree(room(), panes(&[])).unwrap();
        let mut actions = Actions::default();
        let show = Action::SetVisible(true);
        assert!(
            actions
                .run(&mut tree, &tx, root(), Action::Isolate)
                .is_none()
        );
        assert!(actions.run(&mut tree, &tx, pane(5), show).is_none());
        let leaf = request(&rx, selector());
        assert!(rx.try_recv().is_err());
        let results = actions.receive(&mut tree, &tx, leaf, room(), selector(), Ok(panes(&[5])));
        let executed: Vec<_> = results
            .into_iter()
            .filter(|e| matches!(e, Effect::Execute(..)))
            .collect();
        assert_eq!(executed, [Effect::Execute(pane(5), show)]);
        assert!(tree.loading.is_empty() && tree.error_of(&pane(6)).is_some());
        assert!(actions.run(&mut tree, &tx, pane(6), show).is_none());
        let retry = request(&rx, selector());
        assert_ne!(leaf, retry);
        assert!(
            actions
                .receive(&mut tree, &tx, leaf, room(), selector(), Ok(panes(&[5, 6])))
                .is_empty()
        );
        assert!(tree.loading.contains(&pane(6)));
        assert_eq!(
            actions.receive(
                &mut tree,
                &tx,
                retry,
                room(),
                selector(),
                Ok(panes(&[5, 6]))
            ),
            [Effect::Execute(pane(6), show)]
        );
        assert!(tree.errors_vm().is_empty());
    }

    #[test]
    fn a_tree_returned_for_a_different_room_cannot_trigger_the_waiting_action() {
        let (tx, rx) = mpsc::channel();
        let mut tree = model();
        let mut actions = Actions::default();
        assert!(
            actions
                .run(&mut tree, &tx, root(), Action::Isolate)
                .is_none()
        );
        let epoch = request(&rx, None);
        let mut wrong = panes(&[5, 6]);
        wrong.rooms[0].refno = "9001_2".into();
        let effects = actions.receive(&mut tree, &tx, epoch, room(), None, Ok(wrong));
        assert!(!tree.is_fetched(room()) && tree.error_of(&root()).is_some());
        assert!(!effects.iter().any(|e| matches!(e, Effect::Execute(..))));
        assert!(tree.loading.is_empty() && actions.pending.is_empty());
    }

    #[test]
    fn reset_discards_old_roots_trees_actions_and_wrong_selectors() {
        let (tx, rx) = mpsc::channel();
        let mut tree = model();
        let mut actions = Actions::default();
        actions.begin_roots(&mut tree, &tx);
        let data::Req::SpatialRooms { epoch: old_roots } = rx.try_recv().unwrap() else {
            panic!()
        };
        assert!(
            actions
                .run(&mut tree, &tx, root(), Action::Isolate)
                .is_none()
        );
        let old = request(&rx, None);
        actions.reset(&mut tree);
        actions.begin_roots(&mut tree, &tx);
        let data::Req::SpatialRooms { epoch } = rx.try_recv().unwrap() else {
            panic!()
        };
        assert!(!actions.accept_roots(old_roots));
        assert!(actions.accept_roots(epoch));
        assert!(!actions.accept_roots(epoch));
        tree = model();
        assert!(actions.run(&mut tree, &tx, root(), Action::Focus).is_none());
        let new = request(&rx, None);
        assert!(
            actions
                .receive(&mut tree, &tx, old, room(), None, Ok(panes(&[5, 6])))
                .is_empty()
        );
        assert!(
            actions
                .receive(&mut tree, &tx, new, room(), selector(), Ok(panes(&[5, 6])))
                .is_empty()
        );
        assert!(!tree.is_fetched(room()));
        assert_eq!(
            actions.receive(&mut tree, &tx, new, room(), None, Ok(panes(&[5, 6]))),
            [Effect::Execute(root(), Action::Focus)]
        );
    }

    #[test]
    fn counts_only_follow_the_current_list_once_and_expire_on_refresh() {
        let (tx, rx) = mpsc::channel();
        let mut tree = model();
        let mut actions = Actions::default();
        let requested = || match rx.try_recv().unwrap() {
            data::Req::SpatialRooms { epoch } => epoch,
            _ => panic!("应先取在册房间清单"),
        };
        actions.begin_roots(&mut tree, &tx);
        let old = requested();
        assert!(!actions.accept_counts(old));
        assert!(actions.accept_roots(old));
        actions.begin_roots(&mut tree, &tx);
        let new = requested();
        assert!(!actions.accept_counts(old));
        assert!(actions.accept_roots(new));
        assert!(!actions.accept_counts(old));
        assert!(actions.accept_counts(new));
        assert!(!actions.accept_counts(new));

        actions.begin_roots(&mut tree, &tx);
        let last = requested();
        assert!(actions.accept_roots(last));
        actions.reset(&mut tree);
        assert!(!actions.accept_counts(last));
    }

    #[test]
    fn cancel_frame_keeps_the_load_and_visibility_only() {
        let (tx, rx) = mpsc::channel();
        let mut tree = model();
        let mut actions = Actions::default();
        for action in [
            Action::Focus,
            Action::LoadModels {
                confirmed: true,
                frame: true,
            },
            Action::SetVisible(false),
        ] {
            assert!(actions.run(&mut tree, &tx, root(), action).is_none());
        }
        let id = request(&rx, None);
        actions.cancel_frame();
        assert_eq!(
            actions.receive(&mut tree, &tx, id, room(), None, Ok(panes(&[5, 6]))),
            [
                Effect::Execute(
                    root(),
                    Action::LoadModels {
                        confirmed: true,
                        frame: false
                    }
                ),
                Effect::Execute(root(), Action::SetVisible(false)),
            ]
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn disconnected_transport_and_failed_replies_never_leave_a_waiter() {
        let (tx, rx) = mpsc::channel();
        let mut tree = model();
        let mut actions = Actions::default();
        assert!(actions.run(&mut tree, &tx, root(), Action::Focus).is_none());
        let id = request(&rx, None);
        let errors = actions.receive(
            &mut tree,
            &tx,
            id,
            room(),
            None,
            Err(SpatialError::RoomNotFound("未生成".into())),
        );
        assert!(matches!(errors.first(), Some(Effect::Warn(_))));
        assert!(tree.error_of(&root()).is_some() && tree.loading.is_empty());
        assert!(
            actions
                .run(&mut tree, &tx, root(), Action::Isolate)
                .is_none()
        );
        let retry = request(&rx, None);
        drop(rx);
        let errors = actions.receive(&mut tree, &tx, retry, room(), None, Ok(panes(&[])));
        assert!(matches!(errors.as_slice(), [Effect::Warn(_)]));
        assert!(tree.error_of(&pane(5)).is_some() && tree.loading.is_empty());
        assert!(actions.pending.is_empty() && actions.requests.is_empty());
        actions.reset(&mut tree);
        tree = model();
        assert!(matches!(
            actions.run(&mut tree, &tx, root(), Action::Focus),
            Some(Effect::Warn(_))
        ));
        assert!(tree.loading.is_empty());
    }

    #[test]
    fn an_action_requests_only_one_round_of_64_groups() {
        let (tx, rx) = mpsc::channel();
        let mut tree = model();
        let mut actions = Actions::default();
        let units: Vec<_> = (1..=65)
            .map(|i| {
                json!({
                    "noun":"BRAN", "count":1, "min_distance":1., "refno":format!("9002_{i}")
                })
            })
            .collect();
        let data = json!({"leaves_inline":false, "rooms":[{"refno":"9001_1","room_num":"R1","count":65,
            "specs":[{"spec_value":5,"count":65,"unit_types":[{"noun":"BRAN","count":65,"units":units}]}]}]});
        tree.set_tree(room(), serde_json::from_value(data.clone()).unwrap())
            .unwrap();
        assert!(
            actions
                .run(&mut tree, &tx, root(), Action::Isolate)
                .is_none()
        );
        let requests: Vec<_> = rx.try_iter().collect();
        assert_eq!(requests.len(), 64);
        let mut results = vec![];
        for (index, req) in requests.into_iter().enumerate() {
            let data::Req::SpatialRoomTree { epoch, only, .. } = req else {
                panic!()
            };
            let mut reply = data.clone();
            reply["rooms"][0]["specs"][0]["unit_types"][0]["units"][index]["elements"] = json!([
                {"noun":"ELBO","distance":0.,"refno":format!("9003_{}",index+1)}
            ]);
            assert!(results.is_empty());
            results.extend(actions.receive(
                &mut tree,
                &tx,
                epoch,
                room(),
                only,
                Ok(serde_json::from_value(reply).unwrap()),
            ));
        }
        assert_eq!(results, [Effect::Execute(root(), Action::Isolate)]);
        assert_eq!(tree.refnos_under(&root()).len(), 64);
        assert!(tree.loading.is_empty() && rx.try_recv().is_err());
    }
}
