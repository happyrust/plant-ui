//! 房间视图只给发起聚焦的那一次请求取景。页签查询、重装和开关不产生新的取景意图。
use super::{App, RefU64, build_room_detail, data, expand_room_model_targets, logs};
use aios_core::GeomInstQuery;
use plant_ui::{
    CameraPose, Cmd, IsolateMatching, ModelAction,
    vm::{RoomDetailVm, RoomViewVm, TruncationVm, WorkbenchVm},
};
use plant_ui_data::room::RoomDetail;
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc::Sender,
};

/// 交给视口的房间体图层指令（2026-09-29 直段截断计划 M4）：挂上一间房、拨开关、撤掉。
pub(super) enum RoomVolumeUpdate {
    Set(plant_ui_view3d::RoomVolumeBatch),
    Truncate(bool),
    Clear,
}

type Scopes = HashMap<RefU64, Vec<RefU64>>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Query {
    id: u64,
    room: RefU64,
}

#[derive(Clone, Copy)]
pub(super) enum Target {
    Focus,
    Pane,
    Prefetch,
}

/// 重装不会产生取景意图。Home 只恢复尚未完成的那一次聚焦。
#[derive(Clone, Copy)]
enum Framing {
    Focus,
    Cancelled,
    Reload,
}

struct Active {
    detail: RoomDetail,
    return_camera: Option<CameraPose>,
    epoch: u64,
    awaiting: Option<Framing>,
    volume_failed: bool,
    announced: Option<plant_ui_view3d::RoomClipStatus>,
}

#[derive(Default)]
pub(super) struct RoomView {
    next_id: u64,
    viewport: Option<(Query, Framing)>,
    pane_request: Option<Query>,
    refresh: Option<Query>,
    pane: Option<RefU64>,
    auto: bool,
    mirror_unavailable: bool,
    active: Option<Active>,
    updates: Vec<RoomVolumeUpdate>,
}

impl RoomView {
    fn next(&mut self) -> u64 {
        self.next_id = self.next_id.wrapping_add(1);
        self.next_id
    }

    pub fn drain(&mut self) -> impl Iterator<Item = RoomVolumeUpdate> + '_ {
        self.updates.drain(..)
    }

    pub fn pane(&self) -> Option<RefU64> {
        self.pane
    }

    pub fn nav_room(&self) -> Option<RefU64> {
        (!self.auto).then_some(self.pane).flatten()
    }

    pub fn can_prefetch(&self, in_registry: bool) -> bool {
        in_registry && !self.mirror_unavailable
    }

    /// 模型服务地址改变后允许再次探测镜像。数据源重连由 reset 清理视图。
    pub fn endpoint_changed(&mut self) {
        self.mirror_unavailable = false;
    }

    pub fn clear_pane(&mut self, vm: &mut RoomDetailVm) {
        self.pane = None;
        self.pane_request = None;
        self.auto = false;
        *vm = RoomDetailVm::Uninit;
    }

    pub fn cancel_frame(&mut self) {
        self.frame_intent(Framing::Cancelled);
    }

    pub fn fit(&mut self) {
        self.frame_intent(Framing::Focus);
    }

    fn frame_intent(&mut self, intent: Framing) {
        if let Some((_, frame)) = &mut self.viewport {
            *frame = intent;
        } else if let Some(active) = &mut self.active
            && matches!(active.awaiting, Some(Framing::Focus | Framing::Cancelled))
        {
            active.awaiting = Some(intent);
        }
    }

    pub fn return_camera(&self) -> Option<CameraPose> {
        self.active.as_ref()?.return_camera
    }

    pub fn leave(&mut self, hud: &mut Option<RoomViewVm>) {
        self.viewport = None;
        *hud = None;
        self.refresh = None;
        if self.active.take().is_some() {
            self.updates.push(RoomVolumeUpdate::Clear);
        }
    }

    pub fn reset(&mut self, vm: &mut WorkbenchVm) {
        self.leave(&mut vm.room_view);
        self.clear_pane(&mut vm.room_detail);
        self.mirror_unavailable = false;
    }

    /// 页签预取可以另问一间房，不抢占正在进入的视图。
    fn request(&mut self, room: RefU64, target: Target) -> Query {
        let query = Query {
            id: self.next(),
            room,
        };
        if matches!(target, Target::Focus) {
            self.refresh = None;
            if let Some(active) = &mut self.active
                && active.awaiting.is_some()
            {
                active.awaiting = Some(Framing::Reload);
            }
            self.viewport = Some((query, Framing::Focus));
        }
        self.pane = Some(room);
        self.auto = matches!(target, Target::Prefetch);
        self.pane_request = Some(query);
        query
    }

    fn claim(&mut self, query: Query) -> Option<(bool, Option<Framing>)> {
        let pane = self
            .pane_request
            .take_if(|pending| *pending == query)
            .is_some();
        let frame = self
            .viewport
            .take_if(|(pending, _)| *pending == query)
            .map(|(_, frame)| frame);
        (pane || frame.is_some()).then_some((pane, frame))
    }
}

/// 只借用本次视口操作需要的宿主资源，几何和图层仍由 View3d 处理。
pub(super) struct Scene<'a> {
    view: &'a mut RoomView,
    camera: Option<CameraPose>,
    vm: &'a mut WorkbenchVm,
    commands: &'a mut Vec<Cmd>,
    scopes: &'a Scopes,
    tx: &'a Sender<data::Req>,
    logs: &'a mut logs::LogBuffer,
}

impl App {
    pub(super) fn room_scene(&mut self) -> Scene<'_> {
        Scene {
            view: &mut self.room_view,
            camera: self.camera_pose,
            vm: &mut self.vm,
            commands: &mut self.view3d_commands,
            scopes: &self.tree.eyes.scopes,
            tx: &self.bridge.req,
            logs: &mut self.logs,
        }
    }

    pub(super) fn request_room(&mut self, room: RefU64, target: Target) {
        let Query { id, .. } = self.room_view.request(room, target);
        self.vm.room_detail.begin_query();
        if self
            .bridge
            .req
            .send(data::Req::RoomDetail {
                id,
                room,
                routes: matches!(target, Target::Focus),
            })
            .is_err()
        {
            self.receive_room_detail(
                id,
                room,
                Err(anyhow::anyhow!("数据线程已断开，取不到房间详情")),
            );
        }
    }

    pub(super) fn receive_room_detail(
        &mut self,
        id: u64,
        room: RefU64,
        result: anyhow::Result<Option<RoomDetail>>,
    ) {
        if self.room_view.refresh == Some(Query { id, room }) {
            self.room_view.refresh = None;
            let result = result.and_then(|d| {
                d.filter(|detail| detail.room == room)
                    .ok_or_else(|| anyhow::anyhow!("房间已变更，请刷新清单"))
            });
            if let Ok(detail) = &result {
                self.room_panel_cache.insert(room, detail.panels.clone());
                if self.room_view.pane() == Some(room) && self.room_view.pane_request.is_none() {
                    self.vm.room_detail = RoomDetailVm::Ready(build_room_detail(detail));
                }
            }
            self.room_scene().refresh_detail(result);
            return;
        }
        let Some((for_pane, frame)) = self.room_view.claim(Query { id, room }) else {
            return;
        };
        let result = result.and_then(|detail| {
            anyhow::ensure!(
                detail.as_ref().is_none_or(|d| d.room == room),
                "房间详情与请求的房间不一致"
            );
            Ok(detail)
        });
        match result {
            Ok(Some(detail)) => {
                self.room_view.mirror_unavailable = false;
                self.room_panel_cache.insert(room, detail.panels.clone());
                if for_pane {
                    self.room_view.auto = false;
                    self.vm.room_detail = RoomDetailVm::Ready(build_room_detail(&detail));
                }
                if let Some((panel, pending)) = self.xray_room_pending
                    && pending == room
                {
                    self.finish_room_xray(panel, room, detail.panels.clone());
                }
                if let Some(frame) = frame {
                    let truncate = self.settings_state.saved.room_view_truncate_tubes;
                    let only_room = self.settings_state.saved.room_view_only_room;
                    self.room_scene().enter(detail, frame, truncate, only_room);
                }
            }
            Ok(None) => {
                let message = format!("房间 {room} 在库里查不到，可能已被删除");
                if for_pane {
                    self.room_view.auto = false;
                    self.vm.room_detail = RoomDetailVm::Failed(message.clone());
                }
                self.logs.warn(&mut self.vm.logs, message);
            }
            Err(e) => {
                let mirror_unavail = e.downcast_ref::<data::MirrorFeatureUnavailable>().is_some();
                if mirror_unavail {
                    self.room_view.mirror_unavailable = true;
                }
                let text = logs::error_chain(&e);
                if mirror_unavail && frame.is_none() && for_pane && self.room_view.auto {
                    self.room_view.clear_pane(&mut self.vm.room_detail);
                    let key = format!("房间详情镜像不可用|{text}");
                    if self.mirror_error_said.as_deref() != Some(key.as_str()) {
                        self.logs.warn(
                            &mut self.vm.logs,
                            format!("当前接入点未开通直连镜像，房间详情暂不可自动展示：{text}"),
                        );
                        self.mirror_error_said = Some(key);
                    }
                } else {
                    if for_pane {
                        self.room_view.auto = false;
                        self.vm.room_detail =
                            RoomDetailVm::Failed(format!("房间详情查询失败：{text}"));
                    }
                    let key = format!("房间详情查询失败|{text}");
                    if !mirror_unavail || self.mirror_error_said.as_deref() != Some(key.as_str()) {
                        self.logs
                            .error(&mut self.vm.logs, "房间详情查询失败", &e, None);
                        if mirror_unavail {
                            self.mirror_error_said = Some(key);
                        }
                    }
                }
            }
        }
    }

    pub(super) fn leave_room_view(&mut self) {
        self.room_view.leave(&mut self.vm.room_view);
    }

    pub(super) fn set_tube_truncation(&mut self, on: bool) {
        self.settings_state.set_room_view_truncate_tubes(on);
        let saved = self.settings_state.saved.clone();
        self.persist_settings(&saved);
        self.room_scene().truncate(on);
    }

    pub(super) fn set_room_view_only_room(&mut self, on: bool) {
        self.settings_state.set_room_view_only_room(on);
        let saved = self.settings_state.saved.clone();
        self.persist_settings(&saved);
        self.room_scene().only_room(on);
    }
}

impl Scene<'_> {
    fn isolate(&mut self) {
        if let (Some(active), Some(hud)) = (&self.view.active, &self.vm.room_view) {
            self.commands.push(Cmd::Model(room_view_isolate(
                &active.detail,
                hud.only_room,
                self.scopes,
                active.volume_failed,
            )));
        }
    }

    fn enter(&mut self, detail: RoomDetail, frame: Framing, truncate: bool, only_room: bool) {
        if !self.vm.view3d.as_ref().is_some_and(|view| view.live) {
            return;
        }
        if detail.panels.is_empty() && detail.member_refnos.is_empty() {
            // 空房壳是正常现象：房间参照模型里有这间房，但它没有面板，也就取不到
            // 房间体与成员。按信息说一句就走，不升级成警告。
            self.logs.info(
                &mut self.vm.logs,
                format!(
                    "房间 {} 是空房壳（没有面板也没有成员），无处取景",
                    detail.room_num
                ),
            );
            return;
        }
        let room = detail.room;
        self.view.updates.push(RoomVolumeUpdate::Clear);
        self.logs.info(
            &mut self.vm.logs,
            format!(
                "房间视图：{} · 面板 {} · 成员 {} · 截断直段 {} · 只显示本房间 {}",
                detail.room_num,
                detail.panels.len(),
                detail.member_count,
                if truncate { "开" } else { "关" },
                if only_room { "开" } else { "关" },
            ),
        );
        if let Some(error) = &detail.route_members_error {
            self.logs.warn(
                &mut self.vm.logs,
                format!("房间 {}：{error}；部分房外管件可能仍可见", detail.room_num),
            );
        }
        self.vm.room_view = Some(RoomViewVm {
            room,
            room_num: detail.room_num.clone(),
            member_count: detail.member_count,
            truncate,
            only_room,
            truncation: TruncationVm::Loading { done: 0, total: 0 },
        });
        // Switching rooms belongs to the same visit. Keep the original view.
        let return_camera = self.view.return_camera().or(self.camera);
        self.view.active = Some(Active {
            detail,
            return_camera,
            epoch: 0,
            awaiting: Some(frame),
            volume_failed: false,
            announced: None,
        });
        self.isolate();
        self.request_volume();
    }

    pub fn reload(&mut self) {
        // A newer focus owns the camera and the next membership snapshot.
        if self.view.viewport.is_some() {
            return;
        }
        let id = self.view.next();
        let Some(active) = &mut self.view.active else {
            return;
        };
        let room = active.detail.room;
        self.view.refresh = Some(Query { id, room });
        active.epoch = id;
        active.awaiting.get_or_insert(Framing::Reload);
        self.view.updates.push(RoomVolumeUpdate::Clear);
        if let Some(hud) = &mut self.vm.room_view {
            hud.truncation = TruncationVm::Loading { done: 0, total: 0 };
        }
        self.isolate();
        if self
            .tx
            .send(data::Req::RoomDetail {
                id,
                room,
                routes: true,
            })
            .is_err()
        {
            self.view.refresh = None;
            self.refresh_detail(Err(anyhow::anyhow!("数据线程已断开")));
        }
    }

    fn refresh_detail(&mut self, result: anyhow::Result<RoomDetail>) {
        let Some(active) = self.view.active.as_mut() else {
            return;
        };
        match result {
            Ok(detail) => {
                if let Some(hud) = &mut self.vm.room_view {
                    hud.member_count = detail.member_count;
                    hud.room_num = detail.room_num.clone();
                }
                if let Some(reason) = &detail.route_members_error {
                    self.logs.warn(
                        &mut self.vm.logs,
                        format!("房间 {}：{reason}", detail.room_num),
                    );
                }
                active.detail = detail;
                self.isolate();
                self.request_volume();
            }
            Err(error) => {
                active.awaiting = None;
                self.fallback(format!("无法刷新房间分支清单：{error}"), false);
            }
        }
    }

    fn request_volume(&mut self) {
        let epoch = self.view.next();
        let Some(active) = &mut self.view.active else {
            return;
        };
        let room = active.detail.room;
        active.epoch = epoch;
        active.awaiting.get_or_insert(Framing::Reload);
        active.announced = None;
        let error = if active.detail.panels.is_empty() {
            "房间没有在册面板"
        } else if self
            .tx
            .send(data::Req::RoomVolume {
                epoch,
                room,
                panels: active.detail.panels.clone(),
            })
            .is_err()
        {
            "数据线程已断开，取不到房间体"
        } else {
            return;
        };
        self.settle(epoch, room, Err(anyhow::anyhow!(error)));
    }

    pub fn settle(&mut self, epoch: u64, room: RefU64, result: anyhow::Result<Vec<GeomInstQuery>>) {
        if self.view.refresh.is_some() {
            return;
        }
        let Some(ctx) = self
            .view
            .active
            .as_mut()
            .filter(|ctx| ctx.epoch == epoch && ctx.detail.room == room)
        else {
            return;
        };
        // 成功、兜底共用同一次消费，重复回包不会再改图层或动相机。
        let Some(intent) = ctx.awaiting.take() else {
            return;
        };
        let frame = matches!(intent, Framing::Focus);
        let Some(hud) = self.vm.room_view.as_mut() else {
            return;
        };
        let truncate = hud.truncate;
        let records = match result {
            Ok(records) if !records.is_empty() => records,
            Ok(_) => return self.fallback("在册面板都还没有模型".to_owned(), frame),
            Err(error) => {
                return self.fallback(
                    format!("房间体取不到：{}", logs::error_chain(&error)),
                    frame,
                );
            }
        };
        let found: HashSet<RefU64> = records.iter().map(|record| record.refno.refno()).collect();
        let missing = ctx
            .detail
            .panels
            .iter()
            .filter(|panel| !found.contains(panel))
            .count();
        // 缺面板就不截：宁可不截，也不按半个房间截。半透明照样画，看得见缺在哪。
        let unavailable =
            (missing > 0).then(|| format!("{missing} 块在册面板没有模型，房间体不全"));
        let recovered = std::mem::take(&mut ctx.volume_failed);
        if frame && let Some((min_mm, max_mm)) = plant_ui_view3d::panel_bounds_mm(&records) {
            self.commands
                .push(Cmd::Model(plant_ui::ModelAction::FocusBounds {
                    min_mm,
                    max_mm,
                }));
        }
        self.view
            .updates
            .push(RoomVolumeUpdate::Set(plant_ui_view3d::RoomVolumeBatch {
                generation: epoch,
                panels: records,
                carriers: ctx.detail.tube_carriers.clone(),
                components: ctx.detail.straight_components.clone(),
                members: ctx.detail.member_refnos.clone(),
                route_members: ctx.detail.route_members.clone(),
                route_paths: ctx.detail.route_paths.clone(),
                routes_incomplete: ctx.detail.route_members_error.is_some(),
                truncate,
                unavailable,
            }));
        if recovered {
            self.isolate();
        }
    }

    fn fallback(&mut self, reason: String, frame: bool) {
        let (Some(ctx), Some(hud)) = (self.view.active.as_mut(), self.vm.room_view.as_mut()) else {
            return;
        };
        ctx.volume_failed = true;
        ctx.announced = None;
        let room_num = ctx.detail.room_num.clone();
        let focus = frame.then(|| room_view_fallback_focus(&ctx.detail, self.scopes));
        hud.truncation = TruncationVm::Unavailable(reason.clone());
        self.isolate();
        if let Some(refnos) = focus.filter(|targets| !targets.is_empty()) {
            self.commands
                .push(Cmd::Model(ModelAction::FocusGroup { refnos }));
        }
        self.view.updates.push(RoomVolumeUpdate::Clear);
        self.logs.warn(
            &mut self.vm.logs,
            format!("房间 {room_num} 的房间体不可用：{reason}；这次不截断直段"),
        );
    }

    fn truncate(&mut self, on: bool) {
        let Some(ctx) = self.view.active.as_mut() else {
            return;
        };
        ctx.announced = None;
        if !ctx.volume_failed {
            self.view.updates.push(RoomVolumeUpdate::Truncate(on));
        }
        if let Some(view) = self.vm.room_view.as_mut() {
            view.truncate = on;
        }
        self.logs.info(
            &mut self.vm.logs,
            if on {
                "直段截断已开：管线到断面或边界管件为止，重新进入房间后再显示"
            } else {
                "直段截断已关：整根分支显示"
            },
        );
    }

    fn only_room(&mut self, on: bool) {
        let Some(view) = self.vm.room_view.as_mut() else {
            return;
        };
        view.only_room = on;
        self.isolate();
        self.logs.info(
            &mut self.vm.logs,
            if on {
                "只显示本房间已开：截断时也保留同分支在房内或跨墙的管件"
            } else {
                "只显示本房间已关：同一装载范围里的其它模型照常显示"
            },
        );
    }

    /// 视口上一拍的截断回执抄进 HUD；做完（或不可用）那一刻说一句日志。
    pub fn sync_room_clip(&mut self, status: Option<plant_ui_view3d::RoomClipStatus>) {
        let (Some(ctx), Some(status)) = (self.view.active.as_mut(), status) else {
            return;
        };
        // 兜底之后的「不可用」是宿主定的；帧号不对的是上一间房（或重装前）的回执。
        if ctx.awaiting.is_some()
            || ctx.volume_failed
            || status.generation != ctx.epoch
            || self
                .vm
                .room_view
                .as_ref()
                .is_some_and(|hud| hud.truncate != status.truncate)
        {
            return;
        }
        let settled = matches!(
            status.phase,
            plant_ui_view3d::RoomClipPhase::Ready | plant_ui_view3d::RoomClipPhase::Unavailable(_)
        );
        let announce = settled && ctx.announced.as_ref() != Some(&status);
        if announce {
            ctx.announced = Some(status.clone());
        }
        let room_num = ctx.detail.room_num.clone();
        if let Some(view) = self.vm.room_view.as_mut() {
            view.truncation = truncation_vm(&status);
        }
        if !announce {
            return;
        }
        match &status.phase {
            plant_ui_view3d::RoomClipPhase::Unavailable(reason) => self.logs.warn(
                &mut self.vm.logs,
                format!("房间 {room_num} 的房间体不可用：{reason}；这次不截断直段"),
            ),
            _ if status.truncate => self.logs.info(
                &mut self.vm.logs,
                format!("直段截断：{room_num} · {}", truncation_summary(&status)),
            ),
            _ => {}
        }
    }
}

/// 房间视图的隔离指令（直段截断计划 §4.4；2026-12-08 起由「只显示本房间」定，不再跟着截断开关走）。
///
/// - 只显示本房间：基础集合只认成员和分支 refno，视口只在截断就绪时临时补回相交的路由构件。
/// - 关着（出厂）：成员经已加载范围展开，refno 或 owner 命中都留，同一装载范围里不属于这间房的
///   模型照常显示。这间房的分支出了房间之后的那一截由视口按位置藏（直段截断、管件整件在外的不画）。
///
/// 面板默认不进来：房间体图层已经把墙画成半透明，场景里的实体面板再亮，就是米色墙叠着蓝色墙。
/// 房间体取不到时（`with_panels`）面板照旧进来，至少看得见墙。
fn room_view_isolate(
    detail: &plant_ui_data::room::RoomDetail,
    only_room: bool,
    scopes: &HashMap<RefU64, Vec<RefU64>>,
    with_panels: bool,
) -> plant_ui::ModelAction {
    let panels: HashSet<RefU64> = detail.panels.iter().copied().collect();
    let wanted = |refno: &RefU64| with_panels || !panels.contains(refno);
    let mut seen = HashSet::new();
    let panel_seed = detail.panels.iter().filter(|_| with_panels);
    if only_room {
        let refnos = panel_seed
            .chain(&detail.member_refnos)
            .chain(&detail.tube_carriers)
            .copied()
            .filter(|refno| wanted(refno) && seen.insert(*refno))
            .collect();
        plant_ui::ModelAction::Isolate {
            refnos,
            matching: IsolateMatching::RoomExact,
        }
    } else {
        let seed: Vec<RefU64> = panel_seed
            .chain(&detail.member_refnos)
            .chain(&detail.tube_carriers)
            .copied()
            .filter(|refno| seen.insert(*refno))
            .collect();
        let refnos = expand_room_model_targets(seed, scopes)
            .into_iter()
            .filter(|refno| wanted(refno))
            .collect();
        plant_ui::ModelAction::Isolate {
            refnos,
            matching: IsolateMatching::RoomScope,
        }
    }
}

/// 房间体取不到时的兜底取景目标：原来的口径，面板在前、成员在后，经已加载范围展开。
fn room_view_fallback_focus(
    detail: &plant_ui_data::room::RoomDetail,
    scopes: &HashMap<RefU64, Vec<RefU64>>,
) -> Vec<RefU64> {
    let mut seen = HashSet::new();
    let targets = detail
        .panels
        .iter()
        .chain(&detail.member_refnos)
        .copied()
        .filter(|refno| seen.insert(*refno))
        .collect();
    expand_room_model_targets(targets, scopes)
}

/// 视口的截断回执 → HUD 芯片那一格。
fn truncation_vm(status: &plant_ui_view3d::RoomClipStatus) -> TruncationVm {
    use plant_ui_view3d::RoomClipPhase;
    match &status.phase {
        RoomClipPhase::Loading { done, total } => TruncationVm::Loading {
            done: *done,
            total: *total,
        },
        RoomClipPhase::Computing { done, total } => TruncationVm::Computing {
            done: *done,
            total: *total,
        },
        RoomClipPhase::Ready => TruncationVm::Ready {
            cut: status.cut,
            hidden: status.hidden,
            whole: status.whole,
            skipped: status.skipped,
            carriers: status.carriers,
            components: status.components,
            found: status.found,
            parts_hidden: status.parts_hidden,
            route: status.route,
        },
        RoomClipPhase::Unavailable(reason) => TruncationVm::Unavailable(reason.clone()),
    }
}

/// 截断做完那一句日志的正文。一段都没找到时不报一串零，说候选几根、为什么没截到。
fn truncation_summary(status: &plant_ui_view3d::RoomClipStatus) -> String {
    let mut summary = tube_summary(status);
    let route = status.route.summary();
    if !route.is_empty() {
        summary.push_str(" · ");
        summary.push_str(&route);
    }
    summary
}

fn tube_summary(status: &plant_ui_view3d::RoomClipStatus) -> String {
    if status.carriers == 0
        && status.components == 0
        && status.found == 0
        && status.parts_hidden == 0
    {
        return "没有可截的直段：这间房的成员里既没有挂直段的分支，也没有直管件".to_owned();
    }
    let candidates = format!(
        "候选分支 {} 根、直管件 {} 件",
        status.carriers, status.components
    );
    if status.found == 0 {
        if status.parts_hidden > 0 {
            return format!(
                "没有截到直段 · 房间外管件 {} 件不画（{candidates}）",
                status.parts_hidden
            );
        }
        return format!(
            "没有截到直段：{candidates}，场景里一段都没找到\
             （所在的 SITE / ZONE 没打开，或者这些分支没有直段）"
        );
    }
    let skipped = if status.skipped > 0 {
        format!(" · 未能截断 {} 段", status.skipped)
    } else {
        String::new()
    };
    let parts = if status.parts_hidden > 0 {
        format!(" · 房间外管件 {} 件不画", status.parts_hidden)
    } else {
        String::new()
    };
    format!(
        "截断 {} 段 · 房间外 {} 段不画 · 整段在内 {} 段{skipped}{parts}（{candidates}）",
        status.cut, status.hidden, status.whole
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use plant_ui::vm::View3dVm;
    use std::sync::mpsc;

    fn scene_test(run: impl FnOnce(&mut Scene<'_>, mpsc::Receiver<data::Req>)) {
        let (tx, rx) = mpsc::channel();
        let mut vm = WorkbenchVm {
            view3d: Some(View3dVm {
                live: true,
                texture: egui::TextureId::Managed(0),
                size: egui::Vec2::ZERO,
                measurement_active: false,
                camera_rot: Default::default(),
                axis_labels: Default::default(),
                grid_cell_mm: 0.,
                dimension_labels: Vec::new(),
                dimension_projection: None,
                hole_labels: Vec::new(),
                background: None,
                line_layers: Default::default(),
                stats: None,
            }),
            ..Default::default()
        };
        run(
            &mut Scene {
                view: &mut RoomView::default(),
                camera: None,
                vm: &mut vm,
                commands: &mut Vec::new(),
                scopes: &Scopes::new(),
                tx: &tx,
                logs: &mut logs::LogBuffer::default(),
            },
            rx,
        );
    }

    fn panel() -> GeomInstQuery {
        let id = aios_core::RefnoEnum::Refno(RefU64(20));
        GeomInstQuery {
            refno: id,
            old_refno: None,
            owner: id,
            world_aabb: serde_json::from_value(
                serde_json::json!({"mins":[1.,2.,3.],"maxs":[4.,5.,6.]}),
            )
            .unwrap(),
            world_trans: Default::default(),
            insts: Vec::new(),
            has_neg: false,
            generic: "PANE".into(),
            pts: None,
            date: None,
        }
    }

    fn volume(rx: &mpsc::Receiver<data::Req>) -> u64 {
        let data::Req::RoomVolume {
            epoch,
            room,
            panels,
        } = rx.try_recv().unwrap()
        else {
            panic!("应查询房间体")
        };
        assert_eq!(room, RefU64(1));
        assert_eq!(panels, [RefU64(20)]);
        epoch
    }

    fn refresh(scene: &mut Scene<'_>, rx: &mpsc::Receiver<data::Req>) {
        let data::Req::RoomDetail {
            id,
            room,
            routes: true,
        } = rx.try_recv().unwrap()
        else {
            panic!("重装必须先刷新分支清单")
        };
        assert!(scene.view.refresh.take() == Some(Query { id, room }));
        assert!(matches!(
            scene.view.drain().collect::<Vec<_>>().as_slice(),
            [RoomVolumeUpdate::Clear]
        ));
        let mut detail = room_detail(&[20], &[10], &[11]);
        detail.room = room;
        detail.route_members = vec![RefU64(17)];
        scene.refresh_detail(Ok(detail));
    }

    fn enter(scene: &mut Scene<'_>, rx: &mpsc::Receiver<data::Req>) -> u64 {
        let request = scene.view.request(RefU64(1), Target::Focus);
        let (true, Some(frame)) = scene.view.claim(request).unwrap() else {
            panic!("同时填充视口和页签")
        };
        scene.enter(room_detail(&[20], &[10], &[11]), frame, true, false);
        assert!(matches!(
            scene.commands.pop(),
            Some(Cmd::Model(ModelAction::Isolate { .. }))
        ));
        assert!(matches!(
            scene.view.drain().next(),
            Some(RoomVolumeUpdate::Clear)
        ));
        volume(rx)
    }

    #[test]
    fn room_visits_restore_the_first_camera_and_forget_it_on_exit() {
        scene_test(|scene, rx| {
            let pose = |z| CameraPose {
                ortho_height: None,
                position: [1., 2., z],
                rotation: [0., 0., 0., 1.],
                focus: [0.; 3],
            };
            scene.camera = Some(pose(5.));
            scene.view.request(RefU64(1), Target::Pane);
            assert!(scene.view.return_camera().is_none());
            enter(scene, &rx);
            scene.camera = Some(pose(2.));
            let mut second = room_detail(&[20], &[10], &[]);
            second.room = RefU64(2);
            scene.enter(second, Framing::Focus, false, false);
            assert_eq!(scene.view.return_camera(), Some(pose(5.)));
            scene.view.leave(&mut scene.vm.room_view);
            assert!(scene.view.return_camera().is_none());
            scene.enter(room_detail(&[20], &[10], &[]), Framing::Focus, false, false);
            assert_eq!(scene.view.return_camera(), Some(pose(2.)));
            scene.view.reset(scene.vm);
            assert!(scene.view.return_camera().is_none());
        });
    }

    #[test]
    fn detail_aba_and_pane_queries_cannot_claim_another_click() {
        let mut view = RoomView::default();
        let first = view.request(RefU64(1), Target::Focus);
        let second = view.request(RefU64(2), Target::Focus);
        let last = view.request(RefU64(1), Target::Focus);
        assert!(view.claim(first).is_none() && view.claim(second).is_none());
        assert_eq!(view.nav_room(), Some(RefU64(1)));
        let prefetch = view.request(RefU64(1), Target::Prefetch);
        assert_eq!(view.nav_room(), None);
        assert!(matches!(
            view.claim(last),
            Some((false, Some(Framing::Focus)))
        ));
        assert!(matches!(view.claim(prefetch), Some((true, None))));
        assert!(view.claim(last).is_none() && view.claim(prefetch).is_none());
        let pane = view.request(RefU64(1), Target::Pane);
        view.clear_pane(&mut RoomDetailVm::Uninit);
        assert!(view.claim(pane).is_none());
        assert!(view.can_prefetch(true) && !view.can_prefetch(false));
        view.mirror_unavailable = true;
        assert!(!view.can_prefetch(true));
    }

    #[test]
    fn locating_something_else_still_draws_the_room_without_moving_the_camera() {
        scene_test(|scene, rx| {
            let epoch = enter(scene, &rx);
            scene.view.cancel_frame();
            scene.settle(epoch, RefU64(1), Ok(vec![panel()]));
            assert!(scene.commands.is_empty());
            assert!(
                matches!(scene.view.drain().next(), Some(RoomVolumeUpdate::Set(batch)) if batch.truncate && batch.generation == epoch)
            );
            scene.settle(epoch, RefU64(1), Ok(Vec::new()));
            assert!(scene.commands.is_empty() && scene.view.drain().next().is_none());
        });
    }

    #[test]
    fn home_restores_the_latest_focus_but_reload_never_creates_one() {
        scene_test(|scene, rx| {
            let old = enter(scene, &rx);
            let new = scene.view.request(RefU64(1), Target::Focus);
            scene.view.cancel_frame();
            scene.view.fit();
            scene.settle(old, RefU64(1), Ok(vec![panel()]));
            assert!(scene.commands.is_empty());
            assert!(matches!(scene.view.drain().collect::<Vec<_>>().as_slice(),
                [RoomVolumeUpdate::Set(batch)] if batch.generation == old));
            let (_, Some(frame)) = scene.view.claim(new).unwrap() else {
                panic!()
            };
            assert!(matches!(frame, Framing::Focus));
            scene.enter(room_detail(&[20], &[10], &[]), frame, true, true);
            let epoch = volume(&rx);
            scene.view.cancel_frame();
            scene.view.fit();
            scene.settle(old, RefU64(1), Ok(Vec::new()));
            scene.settle(epoch, RefU64(2), Ok(Vec::new()));
            scene.settle(epoch, RefU64(1), Ok(vec![panel()]));
            assert!(matches!(scene.commands.as_slice(), [
                Cmd::Model(ModelAction::Isolate { matching: IsolateMatching::RoomExact, .. }),
                Cmd::Model(ModelAction::FocusBounds { min_mm, max_mm })
            ] if *min_mm == [1.,2.,3.] && *max_mm == [4.,5.,6.]));
            scene.commands.clear();
            // The current room's geometry arrived before the reload.
            assert!(matches!(scene.view.drain().collect::<Vec<_>>().as_slice(),
                [RoomVolumeUpdate::Clear, RoomVolumeUpdate::Set(batch)] if batch.generation == epoch));
            scene.reload();
            refresh(scene, &rx);
            scene.view.fit();
            scene.settle(volume(&rx), RefU64(1), Ok(vec![panel()]));
            assert!(matches!(
                scene.commands.as_slice(),
                [
                    Cmd::Model(ModelAction::Isolate { .. }),
                    Cmd::Model(ModelAction::Isolate { .. })
                ]
            ));
        });
    }

    #[test]
    fn fallback_frames_once_and_successful_reload_removes_solid_panels() {
        scene_test(|scene, rx| {
            let epoch = enter(scene, &rx);
            scene.settle(epoch, RefU64(1), Ok(Vec::new()));
            assert!(matches!(scene.commands.as_slice(), [
                Cmd::Model(ModelAction::Isolate { refnos: isolated, .. }),
                Cmd::Model(ModelAction::FocusGroup { refnos })
            ] if isolated.contains(&RefU64(20)) && refnos == &[RefU64(20),RefU64(10)]));
            assert!(matches!(
                scene.view.drain().next(),
                Some(RoomVolumeUpdate::Clear)
            ));
            scene.commands.clear();
            scene.truncate(false);
            assert!(scene.commands.is_empty() && scene.view.drain().next().is_none());
            scene.only_room(true);
            scene.reload();
            refresh(scene, &rx);
            scene.settle(volume(&rx), RefU64(1), Ok(vec![panel()]));
            assert!(
                matches!(scene.view.drain().next(),Some(RoomVolumeUpdate::Set(batch)) if !batch.truncate && batch.route_members == [RefU64(17)])
            );
            assert!(
                matches!(scene.commands.last(), Some(Cmd::Model(ModelAction::Isolate { refnos, matching: IsolateMatching::RoomExact })) if !refnos.contains(&RefU64(20)))
            );
            assert!(
                scene
                    .commands
                    .iter()
                    .all(|c| matches!(c, Cmd::Model(ModelAction::Isolate { .. })))
            );
        });
    }

    #[test]
    fn r124_reload_discards_stale_metadata_and_never_steals_a_new_focus() {
        scene_test(|scene, rx| {
            let old = enter(scene, &rx);
            scene.reload();
            let refresh = scene.view.refresh.expect("reload requested");
            scene.settle(old, RefU64(1), Ok(vec![panel()]));
            assert!(matches!(
                scene.view.drain().collect::<Vec<_>>().as_slice(),
                [RoomVolumeUpdate::Clear]
            ));
            let next = scene.view.request(RefU64(2), Target::Focus);
            assert!(scene.view.refresh.is_none());
            assert!(scene.view.claim(refresh).is_none());
            assert!(scene.view.claim(next).is_some());
            scene.reload();
            assert!(scene.view.refresh.is_some());
            scene.view.leave(&mut scene.vm.room_view);
            assert!(scene.view.refresh.is_none());
        });
    }

    #[test]
    fn failed_or_empty_detail_and_no_renderer_leave_no_framing_for_later() {
        scene_test(|scene, rx| {
            for _ in 0..2 {
                let query = scene.view.request(RefU64(1), Target::Focus);
                assert!(scene.view.claim(query).is_some());
                // 查不到或出错时没有 enter，Home 也不应重建已消费的请求。
                scene.view.fit();
                assert!(scene.view.claim(query).is_none());
            }
            scene.enter(room_detail(&[], &[], &[]), Framing::Focus, false, false);
            scene.vm.view3d = None;
            scene.enter(room_detail(&[20], &[10], &[]), Framing::Focus, true, true);
            assert!(
                scene.vm.room_view.is_none() && scene.commands.is_empty() && rx.try_recv().is_err()
            );
        });
    }

    #[test]
    fn leaving_keeps_the_pane_but_reset_discards_both_and_clears_the_layer() {
        scene_test(|scene, rx| {
            let epoch = enter(scene, &rx);
            let next = scene.view.request(RefU64(2), Target::Focus);
            scene.view.leave(&mut scene.vm.room_view);
            assert!(matches!(scene.view.claim(next), Some((true, None))));
            scene.settle(epoch, RefU64(1), Ok(vec![panel()]));
            assert!(matches!(
                scene.view.drain().collect::<Vec<_>>().as_slice(),
                [RoomVolumeUpdate::Clear]
            ));
            let epoch = enter(scene, &rx);
            let pending = scene.view.request(RefU64(1), Target::Focus);
            scene.view.reset(scene.vm);
            let new = scene.view.request(RefU64(1), Target::Focus);
            assert!(scene.view.claim(pending).is_none());
            assert!(scene.view.claim(new).is_some());
            scene.settle(epoch, RefU64(1), Ok(vec![panel()]));
            assert!(scene.commands.is_empty() && scene.vm.room_view.is_none());
            assert!(matches!(
                scene.view.drain().collect::<Vec<_>>().as_slice(),
                [RoomVolumeUpdate::Clear]
            ));
        });
    }

    #[test]
    fn unsent_volume_falls_back_immediately_and_cancelled_focus_stays_cancelled() {
        scene_test(|scene, rx| {
            drop(rx);
            let query = scene.view.request(RefU64(1), Target::Focus);
            scene.view.cancel_frame();
            let (_, Some(frame)) = scene.view.claim(query).unwrap() else {
                panic!()
            };
            scene.enter(room_detail(&[20], &[10], &[]), frame, true, false);
            assert!(matches!(
                scene.vm.room_view.as_ref().unwrap().truncation,
                TruncationVm::Unavailable(_)
            ));
            assert!(
                scene
                    .commands
                    .iter()
                    .all(|c| matches!(c, Cmd::Model(ModelAction::Isolate { .. })))
            );
        });
    }

    fn room_detail(
        panels: &[u64],
        members: &[u64],
        carriers: &[u64],
    ) -> plant_ui_data::room::RoomDetail {
        let refnos = |ids: &[u64]| ids.iter().map(|id| RefU64(*id)).collect::<Vec<_>>();
        plant_ui_data::room::RoomDetail {
            room: RefU64(1),
            name: "/1RX-RM03-R301".into(),
            room_num: "R301".into(),
            room_code: None,
            panels: refnos(panels),
            member_count: members.len(),
            member_refnos: refnos(members),
            members: Vec::new(),
            pending_recalc: false,
            tube_carriers: refnos(carriers),
            straight_components: Vec::new(),
            route_members: Vec::new(),
            route_paths: Vec::new(),
            route_members_error: None,
        }
    }

    /// 只显示本房间开启：只认 refno，成员 + 截断候选；同一根分支上墙外的阀门不跟进来，面板也不进
    /// （房间体图层画墙）。关闭：原来的口径，经已加载范围展开、owner 命中也算。
    /// 房间体取不到时面板照旧进来。
    #[test]
    fn a_truncating_room_view_isolates_exactly_its_members_and_carriers() {
        let (panel, elbo, bran, valve) = (RefU64(20), RefU64(10), RefU64(11), RefU64(12));
        let detail = room_detail(&[20], &[10], &[11]);
        let scopes = HashMap::from([(bran, vec![elbo, bran, valve])]);

        assert_eq!(
            room_view_isolate(&detail, true, &scopes, false),
            plant_ui::ModelAction::Isolate {
                refnos: vec![elbo, bran],
                matching: IsolateMatching::RoomExact,
            }
        );
        assert_eq!(
            room_view_isolate(&detail, false, &scopes, false),
            plant_ui::ModelAction::Isolate {
                refnos: vec![elbo, bran, valve],
                matching: IsolateMatching::RoomScope,
            }
        );
        let plant_ui::ModelAction::Isolate { refnos, .. } =
            room_view_isolate(&detail, true, &scopes, true)
        else {
            panic!("房间视图发的是隔离");
        };
        assert_eq!(refnos, vec![panel, elbo, bran]);
        // 兜底取景：面板在前、成员在后，经已加载范围展开。
        assert_eq!(
            room_view_fallback_focus(&detail, &scopes),
            vec![panel, elbo, bran, valve]
        );
    }
    /// 视口回执照原样进 HUD；做完那一句日志说清各几段与候选几根，「未能截断」只在有的时候说。
    /// 一段都没找到时不报一串零，说为什么没截到。
    #[test]
    fn truncation_receipts_map_onto_the_hud_and_the_log() {
        use plant_ui_view3d::{RoomClipPhase, RoomClipStatus};
        let status = |phase, skipped| RoomClipStatus {
            generation: 1,
            truncate: true,
            phase,
            cut: 3,
            hidden: 5,
            whole: 7,
            skipped,
            carriers: 4,
            components: 2,
            found: 15 + skipped,
            parts_hidden: 0,
            route: Default::default(),
        };
        assert_eq!(
            truncation_vm(&status(RoomClipPhase::Ready, 0)),
            TruncationVm::Ready {
                cut: 3,
                hidden: 5,
                whole: 7,
                skipped: 0,
                carriers: 4,
                components: 2,
                found: 15,
                parts_hidden: 0,
                route: Default::default(),
            }
        );
        assert_eq!(
            truncation_vm(&status(RoomClipPhase::Computing { done: 2, total: 9 }, 0)),
            TruncationVm::Computing { done: 2, total: 9 }
        );
        assert_eq!(
            truncation_vm(&status(RoomClipPhase::Unavailable("缺网格".into()), 0)),
            TruncationVm::Unavailable("缺网格".into())
        );
        assert_eq!(
            truncation_summary(&status(RoomClipPhase::Ready, 0)),
            "截断 3 段 · 房间外 5 段不画 · 整段在内 7 段（候选分支 4 根、直管件 2 件）"
        );
        assert!(
            truncation_summary(&status(RoomClipPhase::Ready, 2))
                .contains("整段在内 7 段 · 未能截断 2 段（")
        );

        let nothing_found = RoomClipStatus {
            cut: 0,
            hidden: 0,
            whole: 0,
            found: 0,
            ..status(RoomClipPhase::Ready, 0)
        };
        let summary = truncation_summary(&nothing_found);
        assert!(
            summary.starts_with("没有截到直段：候选分支 4 根、直管件 2 件，场景里一段都没找到"),
            "{summary}"
        );
        assert!(summary.contains("SITE / ZONE"), "{summary}");
        let parts_only = RoomClipStatus {
            parts_hidden: 3,
            ..nothing_found.clone()
        };
        assert_eq!(
            truncation_summary(&parts_only),
            "没有截到直段 · 房间外管件 3 件不画（候选分支 4 根、直管件 2 件）"
        );
        let no_candidates = RoomClipStatus {
            carriers: 0,
            components: 0,
            ..nothing_found
        };
        assert!(truncation_summary(&no_candidates).starts_with("没有可截的直段"));
    }
}
