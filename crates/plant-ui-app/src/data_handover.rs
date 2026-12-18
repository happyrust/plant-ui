//! 新入口「三维数据提资」的宿主一侧：请求、回包，以及 `App` 上接这扇窗的两段。
//!
//! 绘制与判据在 `plant_ui::data_handover` / `plant_ui::data_publish_check`，这里只做往返：
//!
//! - 提资前检查：逐个元素问模型服务（`GET /api/v1/node/model-status`）。只读，不排任何任务。数据已经追平的元素
//!   再问一次房间归属算完没有（`GET /api/v1/element/rooms` 的 `settled`），同样只读。
//!   一批几个一起问，还有下一批时先报一次问到哪了；一批里一个都没问到（连不上、超时），后面的不再发，
//!   按没查成回；窗口不再等这一次了（增删了元素、关了窗），后面的也不再发。
//! - 「更新到最新」：两次执行请求（`POST /api/v1/update/execute`），先发落后的库、回执到了再发需初始化的库
//!   ——队列先进先出，增量更新就排在首次导入前面。
//! - 预览 / 查待删除 / 提交：与旧入口「三维数据接口」打同一组 rs-server 接口。
//!
//! 旧入口的命令与回包一行不动：这里另起一组请求与回包，两边各落各的状态。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use plant_ui::RefU64;
use plant_ui::data_handover::{self as window, Action};
use plant_ui::data_publish::{DeletionCandidate, PublishPreviewData, PublishRequest};
use plant_ui::data_publish_check::{
    self as check, ElementCheck, ElementFact, NodeModelStatus, Outcome, RoomsFact,
};
use plant_ui::model_update::{Enqueued, Failure};

use crate::data_publish_api::{self, SubmitResult};
use crate::{App, data, logs, model_update_api};

/// 一批一起问几个元素（[`ask_in_batches`]）。一次往返二三十毫秒：元素多时不至于排成一长串，也不把服务端打满。
/// 提资元素不超过这个数就是一批问完，超过了才分批、才有进度可报。
const CHECK_CONCURRENCY: usize = 8;

pub enum Req {
    Check {
        epoch: u64,
        /// 窗口不再等这一次检查时由宿主置位（[`App::drop_stale_handover_check`]）：后面的批次不再发。
        cancel: Arc<AtomicBool>,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
        refnos: Vec<RefU64>,
    },
    Update {
        epoch: u64,
        base: String,
        project: String,
        mdb: String,
        namespace: String,
        lagging: Vec<u32>,
        needs_init: Vec<u32>,
    },
    Preview {
        epoch: u64,
        base: String,
        request: PublishRequest,
    },
    LookupDeletions {
        epoch: u64,
        base: String,
        request: PublishRequest,
    },
    Publish {
        base: String,
        request: PublishRequest,
    },
}

/// 一份执行请求：问了哪些库、回了什么。回执个头大，装箱之后 [`Evt`] 的各变体才不至于大小悬殊。
pub type Executed = Box<(Vec<u32>, anyhow::Result<Enqueued>)>;

pub enum Evt {
    Check {
        epoch: u64,
        outcome: Outcome,
    },
    /// 一次检查问到一半：已经有结局的元素数与总数。元素不止一批、后面还有批次要问时才发。
    CheckProgress {
        epoch: u64,
        done: usize,
        total: usize,
    },
    /// 「更新到最新」的两份回执。`None` = 那一份没有发（名单是空的，或前一份没发成）。
    Update {
        epoch: u64,
        lagging: Option<Executed>,
        needs_init: Option<Executed>,
    },
    Preview(u64, anyhow::Result<PublishPreviewData>),
    Deletions(u64, anyhow::Result<Vec<DeletionCandidate>>),
    Published(PublishRequest, anyhow::Result<SubmitResult>),
}

/// 处理一条请求。`report` 收中途的回音（现在只有检查问到一半时的进度）；回 `None` 的是被作废的检查，不用回包。
pub async fn handle(req: Req, report: impl Fn(Evt)) -> Option<Evt> {
    Some(match req {
        Req::Check {
            epoch,
            cancel,
            base,
            project,
            mdb,
            namespace,
            refnos,
        } => {
            let asked = ask_in_batches(
                &refnos,
                |refno| ask_one(&base, &project, &mdb, &namespace, refno),
                &cancel,
                |done, total| report(Evt::CheckProgress { epoch, done, total }),
            )
            .await?;
            Evt::Check {
                epoch,
                outcome: outcome_of(settle_rooms_route(asked), clock()),
            }
        }
        Req::Update {
            epoch,
            base,
            project,
            mdb,
            namespace,
            lagging,
            needs_init,
        } => {
            if !lagging.is_empty() && !needs_init.is_empty() {
                let (first, second) = model_update_api::update_batch(
                    &base,
                    (&project, &mdb, &namespace),
                    &lagging,
                    &needs_init,
                )
                .await;
                return Some(Evt::Update {
                    epoch,
                    lagging: Some(Box::new((lagging, first))),
                    needs_init: second.map(|reply| Box::new((needs_init, reply))),
                });
            }
            let first = if lagging.is_empty() {
                None
            } else {
                Some(
                    model_update_api::execute(&base, &project, &mdb, &namespace, Some(&lagging))
                        .await,
                )
            };
            // 顺序靠「回执到了再发」保证。前一份没发成就不发后一份：顺序已经保不住了，由人再点一次。
            let second = if needs_init.is_empty() || matches!(first, Some(Err(_))) {
                None
            } else {
                Some(
                    model_update_api::execute(&base, &project, &mdb, &namespace, Some(&needs_init))
                        .await,
                )
            };
            Evt::Update {
                epoch,
                lagging: first.map(|result| Box::new((lagging, result))),
                needs_init: second.map(|result| Box::new((needs_init, result))),
            }
        }
        Req::Preview {
            epoch,
            base,
            request,
        } => Evt::Preview(epoch, data_publish_api::preview(&base, &request).await),
        Req::LookupDeletions {
            epoch,
            base,
            request,
        } => Evt::Deletions(
            epoch,
            data_publish_api::lookup_deletions(&base, &request).await,
        ),
        Req::Publish { base, request } => {
            let result = data_publish_api::submit(&base, &request).await;
            Evt::Published(request, result)
        }
    })
}

/// 一个元素问回来的东西：节点状态，外加房间归属那一问落在哪一档。
type Asked = (RefU64, anyhow::Result<NodeModelStatus>, RoomsRoute);

/// 问一个元素：节点状态；数据已经追平的再问一次房间归属。
async fn ask_one(base: &str, project: &str, mdb: &str, namespace: &str, refno: RefU64) -> Asked {
    let result =
        model_update_api::node_model_status(base, &refno.to_string(), project, mdb, namespace)
            .await;
    // 数据追平了才值得再问房间归属：没追平的库放行不了，不为它多打一次服务端。
    let mut rooms = RoomsRoute::NotAsked;
    let result = match result {
        Ok(mut status) if check::rooms_matter(&status) => {
            let reply = model_update_api::element_rooms(base, refno, project, mdb, namespace).await;
            rooms = RoomsRoute::of(&reply);
            status.rooms = rooms_fact(reply);
            Ok(status)
        }
        other => other,
    };
    (refno, result, rooms)
}

/// 一批 [`CHECK_CONCURRENCY`] 个一起问，按问的顺序回。还有下一批要问时，先把问到哪了报给 `progress`（已问数、总数）。
///
/// - 一批里一个都没问到（全是连不上或超时），模型服务此刻就是够不着：剩下的不再一批批去碰，直接按没查成回。
///   模型服务没开时一个请求约 2 秒才失败，200 个元素原来要碰 25 轮（GitHub #21）。
///   服务端接了连接却不回话时，这一批等到请求超时（15 秒）才回来，同样只等这一批（请求的超时见 `crate::http`）。
/// - `cancel` 置位了（窗口不再等这一次）：后面的批次不再发，回 `None`。已经发出去的那一批等它回来，结果不要。
async fn ask_in_batches<F, Fut>(
    refnos: &[RefU64],
    ask: F,
    cancel: &AtomicBool,
    progress: impl Fn(usize, usize),
) -> Option<Vec<Asked>>
where
    F: Fn(RefU64) -> Fut,
    Fut: Future<Output = Asked>,
{
    let mut asked = Vec::with_capacity(refnos.len());
    for batch in refnos.chunks(CHECK_CONCURRENCY) {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if !asked.is_empty() {
            progress(asked.len(), refnos.len());
        }
        let answers = futures::future::join_all(batch.iter().map(|refno| ask(*refno))).await;
        let unreachable = batch_unreachable(&answers);
        asked.extend(answers);
        if unreachable {
            let rest = &refnos[asked.len()..];
            asked.extend(
                rest.iter()
                    .map(|refno| (*refno, Err(not_asked()), RoomsRoute::NotAsked)),
            );
            break;
        }
    }
    Some(asked)
}

/// 这一批一个都没问到：每个元素的节点状态都是连不上或超时。有一个得到了答复（哪怕是带错误码的拒绝）就不算。
fn batch_unreachable(batch: &[Asked]) -> bool {
    !batch.is_empty()
        && batch.iter().all(|(_, result, _)| {
            result
                .as_ref()
                .is_err_and(|error| model_update_api::failure_of(error).code == "timeout")
        })
}

/// 前一批一个都没问到之后，没有再发的那些元素的结局：同样是没查成。
fn not_asked() -> anyhow::Error {
    anyhow::Error::new(model_update_api::ApiError(Failure::new(
        "timeout",
        "前一批一个都没问到，这一个没有再发",
    )))
}

/// 「检查于 HH:MM:SS」的那个钟点。
pub fn clock() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

/// 个别元素得到「没有这条路由」、整次检查却不是「不支持」时，那几个元素没查成的理由。
const NO_ROUTE_THIS_TIME: &str =
    "模型服务这一次回的是「没有检查用的接口」，而它并不是每一问都这么答：多半是临时的，请重新检查";

/// 把逐个元素的往返结果收成一次检查的结果。
///
/// 失败按服务端给的码分，不解析 message：
/// - 每个元素都得到「没有这条路由」→ 老服务端，整次检查不适用，提资照旧；
/// - 只有个别元素得到「没有这条路由」→ 别的元素问到了（或只是连不上），这台服务不是没有这个接口：多半是网关
///   临时回的，或滚动升级时落到了老实例上。那几个按没查成算，不把整扇窗的检查关掉；
/// - 文件里没有这个元素 → 这个元素已删除；
/// - 其余（连不上、超时、内部错）→ 没查成，既不当最新也不当落后。
fn outcome_of(facts: Vec<(RefU64, anyhow::Result<NodeModelStatus>)>, at: String) -> Outcome {
    let no_route = |result: &anyhow::Result<NodeModelStatus>| {
        result.as_ref().is_err_and(|error| {
            model_update_api::failure_of(error).code == model_update_api::ROUTE_MISSING
        })
    };
    if !facts.is_empty() && facts.iter().all(|(_, result)| no_route(result)) {
        return Outcome::Unsupported(check::UNSUPPORTED_NO_ROUTE.to_owned());
    }
    let mut elements = Vec::with_capacity(facts.len());
    for (refno, result) in facts {
        let fact = match result {
            Ok(status) => ElementFact::Checked(Box::new(status)),
            Err(error) => {
                let failure = model_update_api::failure_of(&error);
                match failure.code.as_str() {
                    // 走到这里就不是「每个元素都没有这条路由」。
                    model_update_api::ROUTE_MISSING => {
                        ElementFact::Failed(NO_ROUTE_THIS_TIME.to_owned())
                    }
                    "REFNO_NOT_FOUND" => ElementFact::Gone,
                    _ => ElementFact::Failed(failed_reason(&failure)),
                }
            }
        };
        elements.push(ElementCheck { refno, fact });
    }
    check::settle(elements, at)
}

/// 没查成的那一句。连不上与超时在请求层归成同一个码（`timeout`），原文是传输层的一句英文（`io: Connection refused`），
/// 前面垫一句人话，原文留在括号里；服务端自己说出来的原因（库文件打不开、水位读不到……）原话照登。
fn failed_reason(failure: &Failure) -> String {
    match failure.code.as_str() {
        "timeout" => format!("连不上模型服务，或请求超时（{}）", failure.message),
        _ => failure.message.clone(),
    }
}

const ROOMS_NO_ROUTE: &str = "这台模型服务没有构件房间归属查询（版本较老）";
const ROOMS_OLD_CALIBER: &str = "这台模型服务的房间归属口径与本界面不一致（版本较老）";
const ROOMS_NO_ROUTE_THIS_TIME: &str = "模型服务这一次回的是「没有房间归属查询」，同一次检查里别的元素却问到了：多半是临时的，请重新检查";

/// 一个元素的房间归属那一问落在哪一档。只用来回答「这台服务有没有这条查询」（[`settle_rooms_route`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoomsRoute {
    /// 没问：数据没追平，或节点状态没查成。
    NotAsked,
    /// 这条查询答了——不管答的是算完了、判不了，还是一个带错误码的拒绝。
    Answered,
    /// 回的是「没有这条路由」。
    Missing,
    /// 没问成：连不上、超时、解不出。说明不了有没有这条查询。
    Failed,
}

impl RoomsRoute {
    fn of(reply: &anyhow::Result<model_update_api::ElementRoomsReply>) -> Self {
        match reply {
            Ok(_) => Self::Answered,
            Err(error) => match model_update_api::failure_of(error).code.as_str() {
                model_update_api::ROUTE_MISSING => Self::Missing,
                "timeout" | "internal" => Self::Failed,
                _ => Self::Answered,
            },
        }
    }
}

/// 同一次检查里别的元素的房间归属问到了，这台服务就有这条查询：个别元素得到的「没有这条路由」不是版本老，
/// 按没查成算（要拦）。全都没有这条路由才是判不了、只提醒（[`rooms_fact`]）。
fn settle_rooms_route(facts: Vec<Asked>) -> Vec<(RefU64, anyhow::Result<NodeModelStatus>)> {
    let answered = facts
        .iter()
        .any(|(_, _, rooms)| *rooms == RoomsRoute::Answered);
    facts
        .into_iter()
        .map(|(refno, mut result, rooms)| {
            if answered
                && rooms == RoomsRoute::Missing
                && let Ok(status) = &mut result
            {
                status.rooms = RoomsFact::Failed(ROOMS_NO_ROUTE_THIS_TIME.to_owned());
            }
            (refno, result)
        })
        .collect()
}

/// 房间归属的答复收成判据要的那一格（ADR-0036 D4）。只看「算完没有」，不看归属本身。
///
/// - 判不了（只提醒）：服务端没有这条查询或口径不同（老版本）、选的是层级容器、房间体制没就绪、服务端自己说判不了。
/// - 还没算完（拦）：`settled = false`，原因照登。
/// - 没查成（拦）：其余失败——连不上、超时、内部错、服务端查不到这个构件。
///
/// 按错误码与答复结构分，不解析 message。
fn rooms_fact(result: anyhow::Result<model_update_api::ElementRoomsReply>) -> RoomsFact {
    let reply = match result {
        Ok(reply) => reply,
        Err(error) => {
            let failure = model_update_api::failure_of(&error);
            return match failure.code.as_str() {
                model_update_api::ROUTE_MISSING => RoomsFact::Unjudged(ROOMS_NO_ROUTE.to_owned()),
                "container" => RoomsFact::Unjudged(failure.message),
                _ => RoomsFact::Failed(failed_reason(&failure)),
            };
        }
    };
    if reply.caliber.as_deref() != Some(data::ELEMENT_ROOMS_CALIBER) {
        return RoomsFact::Unjudged(ROOMS_OLD_CALIBER.to_owned());
    }
    let said = |text: Option<String>| {
        text.map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    let status = reply.status.as_deref().unwrap_or_default().trim();
    if !(status.eq_ignore_ascii_case("ready") || status.eq_ignore_ascii_case("degraded")) {
        return RoomsFact::Unjudged(match said(reply.reason) {
            Some(reason) => format!("房间体制未就绪：{reason}"),
            None => "房间体制未就绪".to_owned(),
        });
    }
    match reply.settled {
        Some(true) => RoomsFact::Settled,
        Some(false) => RoomsFact::Pending(said(reply.settled_reason).unwrap_or_default()),
        None => RoomsFact::Unjudged(
            said(reply.settled_reason)
                .unwrap_or_else(|| "模型服务判断不了这个构件的房间归属算完没有".to_owned()),
        ),
    }
}

/// 请求根本没发出去时给界面的回音：每个元素都算没查成，不让它一直转圈。
fn unsent(refnos: Vec<RefU64>, reason: &str) -> Outcome {
    Outcome::Checked {
        elements: refnos
            .into_iter()
            .map(|refno| ElementCheck {
                refno,
                fact: ElementFact::Failed(reason.to_owned()),
            })
            .collect(),
        at: clock(),
    }
}

const WORKER_DOWN: &str = "数据请求线程不可用";

impl App {
    /// `Cmd::DataHandover` 的处置。
    pub(crate) fn apply_data_handover(&mut self, action: Action) {
        if !self.data_handover_state.claim_action(&action) {
            return;
        }
        match action {
            Action::Open | Action::OpenChecked => {
                // 两扇窗共用预览与确认删除两扇子窗，同时开着会抢同一个子窗：后开的顶掉先开的。
                // 旧窗一次提交在途时不顶——回包要落回它身上。
                if self.data_publish_state.submitting
                    || self.data_publish_state.delete_confirmation_open
                    || self.manual_data_publish_state.submitting
                {
                    self.logs
                        .warn(&mut self.vm.logs, "请先完成当前提资确认或等待提交结果");
                    return;
                }
                self.manual_data_publish_state.open = false;
                self.data_publish_state.open = false;
                if matches!(action, Action::OpenChecked) {
                    self.data_handover_state.request_checked();
                } else {
                    self.data_handover_state.request_open();
                }
            }
            Action::Check { epoch, refnos } => {
                // 新的一次顶掉上一次：上一次要是还在一批批问，后面的不用再发了。
                if let Some((_, cancel)) = self.data_handover_check.take() {
                    cancel.store(true, Ordering::Relaxed);
                }
                let cancel = Arc::<AtomicBool>::default();
                let sent = self
                    .bridge
                    .req
                    .send(data::Req::DataHandover(Req::Check {
                        epoch,
                        cancel: cancel.clone(),
                        base: self.model_api_url.clone(),
                        project: self.vm.project.clone(),
                        mdb: self.mdb.clone(),
                        namespace: self.namespace.clone(),
                        refnos: refnos.clone(),
                    }))
                    .is_ok();
                if sent {
                    self.data_handover_check = Some((epoch, cancel));
                } else {
                    self.data_handover_state
                        .adopt_check(epoch, unsent(refnos, WORKER_DOWN));
                }
            }
            Action::Update {
                epoch,
                lagging,
                needs_init,
            } => {
                // 按钮灰不灰由检查结果定；这里是最后一道（身份没对上、服务不消化执行请求），理由已进日志。
                if !self.model_service_executable() {
                    self.data_handover_state.adopt_update(
                        epoch,
                        [],
                        Some("模型服务此刻不接受执行请求，原因见日志"),
                    );
                    return;
                }
                self.logs.info(
                    &mut self.vm.logs,
                    format!(
                        "提资前更新：更新请求已提交（增量更新 {} 个库、首次导入 {} 个库），任务排上后进度在任务队列里",
                        lagging.len(),
                        needs_init.len()
                    ),
                );
                let sent = self
                    .bridge
                    .req
                    .send(data::Req::DataHandover(Req::Update {
                        epoch,
                        base: self.model_api_url.clone(),
                        project: self.vm.project.clone(),
                        mdb: self.mdb.clone(),
                        namespace: self.namespace.clone(),
                        lagging,
                        needs_init,
                    }))
                    .is_ok();
                if !sent {
                    self.data_handover_state
                        .adopt_update(epoch, [], Some(WORKER_DOWN));
                }
            }
            Action::Preview { epoch, request } => {
                let sent = self
                    .bridge
                    .req
                    .send(data::Req::DataHandover(Req::Preview {
                        epoch,
                        base: self.data_api_url.clone(),
                        request,
                    }))
                    .is_ok();
                if !sent {
                    self.data_handover_state
                        .adopt_preview(epoch, Err(WORKER_DOWN.to_owned()));
                }
            }
            Action::LookupDeletions { epoch, request } => {
                let sent = self
                    .bridge
                    .req
                    .send(data::Req::DataHandover(Req::LookupDeletions {
                        epoch,
                        base: self.data_api_url.clone(),
                        request,
                    }))
                    .is_ok();
                if !sent {
                    self.data_handover_state
                        .adopt_deletions(epoch, Err(WORKER_DOWN.to_owned()));
                }
            }
            Action::Publish(request) => {
                let sent = self
                    .bridge
                    .req
                    .send(data::Req::DataHandover(Req::Publish {
                        base: self.data_api_url.clone(),
                        request,
                    }))
                    .is_ok();
                if !sent {
                    self.data_handover_state
                        .adopt_published(Err(WORKER_DOWN.to_owned()));
                }
            }
        }
    }

    /// 窗口不再等的那一次检查（增删了元素、关了窗，或结果已经收下）：叫数据线程别再发后面的批次。
    /// 每帧画完这扇窗之后对一次。
    pub(crate) fn drop_stale_handover_check(&mut self) {
        if let Some((epoch, cancel)) = &self.data_handover_check
            && self.data_handover_state.checking() != Some(*epoch)
        {
            cancel.store(true, Ordering::Relaxed);
            self.data_handover_check = None;
        }
    }

    /// `Evt::DataHandover` 的处置。
    pub(crate) fn settle_data_handover(&mut self, ctx: &egui::Context, evt: Evt) {
        match evt {
            Evt::Check { epoch, outcome } => self.data_handover_state.adopt_check(epoch, outcome),
            Evt::CheckProgress { epoch, done, total } => {
                self.data_handover_state.adopt_progress(epoch, done, total)
            }
            Evt::Update {
                epoch,
                lagging,
                needs_init,
            } => {
                let replies = [("增量更新", lagging), ("首次导入", needs_init)];
                let failure = replies.iter().find_map(|(kind, executed)| {
                    let error = executed.as_ref()?.1.as_ref().err()?;
                    Some(format!("{kind}没有排上（{}）", logs::error_chain(error)))
                });
                let receipts = replies
                    .iter()
                    .filter_map(|(_, executed)| executed.as_ref()?.1.as_ref().ok());
                if !self
                    .data_handover_state
                    .adopt_update(epoch, receipts, failure.as_deref())
                {
                    return;
                }
                for (kind, executed) in replies {
                    let Some(executed) = executed else {
                        continue;
                    };
                    let (asked, result) = *executed;
                    match result {
                        Ok(receipt) => {
                            self.vm.jobs.enqueued(kind, &receipt);
                            self.logs.info(
                                &mut self.vm.logs,
                                window::receipt_line(kind, &asked, &receipt),
                            );
                            for warning in &receipt.warnings {
                                self.logs
                                    .warn(&mut self.vm.logs, format!("入队告警：{warning}"));
                            }
                        }
                        Err(error) => {
                            self.logs.error(
                                &mut self.vm.logs,
                                format!("提资前更新（{kind}）没有排上"),
                                &error,
                                None,
                            );
                        }
                    }
                }
                // 别等满一拍：刚排上的行尽快出现在队列快照里。
                self.poll_queue_now();
            }
            Evt::Preview(epoch, result) => self
                .data_handover_state
                .adopt_preview(epoch, result.map_err(|error| logs::error_chain(&error))),
            Evt::Deletions(epoch, result) => match result {
                Ok(candidates) => {
                    self.data_handover_state
                        .adopt_deletions(epoch, Ok(candidates));
                }
                Err(error) => {
                    let reason = logs::error_chain(&error);
                    if self
                        .data_handover_state
                        .adopt_deletions(epoch, Err(reason.clone()))
                    {
                        let message = format!("获取待删除提资失败：{reason}");
                        eprintln!("[data_handover_delete_lookup] {message}");
                        self.logs.error(&mut self.vm.logs, message, &error, None);
                    }
                }
            },
            Evt::Published(request, result) => {
                if result
                    .as_ref()
                    .is_err_and(|e| e.is::<crate::data_publish_api::PreviewStale>())
                {
                    self.data_handover_state.form.mark_preview_stale(&request);
                }
                self.data_handover_state.adopt_published(match &result {
                    Ok(response) => Ok(response.message.clone()),
                    Err(error) => Err(logs::error_chain(error)),
                });
                let label = format!(
                    "三维数据提资 · {}",
                    window::category_label(request.category)
                );
                self.handle_publish_result(ctx, &label, request.category.endpoint(), result);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_update_api::ApiError;

    fn api_error(code: &str, message: &str) -> anyhow::Error {
        anyhow::Error::new(ApiError(Failure::new(code, message)))
    }

    fn status(dbnum: u32) -> NodeModelStatus {
        NodeModelStatus {
            dbnum,
            verdict: "latest".into(),
            ..Default::default()
        }
    }

    /// 失败按码分型：元素已删除、没查成、整次不适用——三种出路各不相同，不许混。
    #[test]
    fn failures_are_told_apart_by_code() {
        let outcome = outcome_of(
            vec![
                (RefU64::from(1), Ok(status(8000))),
                (
                    RefU64::from(2),
                    Err(api_error("REFNO_NOT_FOUND", "元素不存在")),
                ),
                (
                    RefU64::from(3),
                    Err(api_error("timeout", "io: Connection refused")),
                ),
                (RefU64::from(4), Err(anyhow::anyhow!("解析响应失败"))),
                (
                    RefU64::from(5),
                    Err(api_error("SOURCE_NOT_FOUND", "库文件打不开")),
                ),
            ],
            "12:00:00".into(),
        );
        let Outcome::Checked { elements, at } = outcome else {
            panic!("该是一次查成了的检查");
        };
        assert_eq!(at, "12:00:00");
        assert!(matches!(&elements[0].fact, ElementFact::Checked(status) if status.dbnum == 8000));
        assert!(matches!(elements[1].fact, ElementFact::Gone));
        // 连不上：原文是传输层的英文，前面垫一句人话；服务端自己说的原因原话照登。
        assert!(matches!(
            &elements[2].fact,
            ElementFact::Failed(reason) if reason == "连不上模型服务，或请求超时（io: Connection refused）"
        ));
        assert!(matches!(elements[3].fact, ElementFact::Failed(_)));
        assert!(
            matches!(&elements[4].fact, ElementFact::Failed(reason) if reason == "库文件打不开")
        );
        assert_eq!(
            elements.iter().map(|e| e.refno).collect::<Vec<_>>(),
            (1..=5).map(RefU64::from).collect::<Vec<_>>(),
            "顺序与问的顺序一致"
        );
    }

    fn no_route() -> anyhow::Result<NodeModelStatus> {
        Err(api_error(model_update_api::ROUTE_MISSING, "HTTP 404: "))
    }

    /// 老服务端没有这条路由：每个元素都得到「没有这条路由」，整次检查不适用，提资照旧、不拦。
    /// 带包封的 404（元素不存在）不算。
    #[test]
    fn a_missing_route_makes_the_whole_check_unsupported() {
        let outcome = outcome_of(
            vec![(RefU64::from(1), no_route()), (RefU64::from(2), no_route())],
            "12:00:00".into(),
        );
        assert!(matches!(outcome, Outcome::Unsupported(_)));
    }

    /// 同一次检查里别的元素问到了，这台服务就有这个接口：个别元素得到的「没有这条路由」按没查成算（要拦），
    /// 不把整扇窗的检查关掉。别的元素只是连不上时同样不算「不支持」：真正的老服务端不会一半连不上。
    #[test]
    fn a_missing_route_among_other_answers_is_a_failed_query() {
        let others: [anyhow::Result<NodeModelStatus>; 3] = [
            Ok(status(8000)),
            Err(api_error("REFNO_NOT_FOUND", "元素不存在")),
            Err(api_error("timeout", "io: Connection refused")),
        ];
        for other in others {
            let outcome = outcome_of(
                vec![(RefU64::from(1), other), (RefU64::from(2), no_route())],
                "12:00:00".into(),
            );
            let Outcome::Checked { elements, .. } = outcome else {
                panic!("有元素问到了（或只是连不上），不该判成不支持");
            };
            assert!(
                matches!(&elements[1].fact, ElementFact::Failed(reason) if reason == NO_ROUTE_THIS_TIME),
                "{:?}",
                elements[1].fact
            );
        }
    }

    fn rooms_reply(
        settled: Option<bool>,
        why: Option<&str>,
    ) -> model_update_api::ElementRoomsReply {
        model_update_api::ElementRoomsReply {
            caliber: Some(data::ELEMENT_ROOMS_CALIBER.to_owned()),
            status: Some("ready".into()),
            settled,
            settled_reason: why.map(str::to_owned),
            ..Default::default()
        }
    }

    /// 房间归属的答复分四种：算完了、还没算完（拦）、判不了（只提醒）、没查成（拦）。按结构与码分。
    #[test]
    fn room_answers_are_told_apart_by_structure_and_code() {
        assert_eq!(
            rooms_fact(Ok(rooms_reply(Some(true), None))),
            RoomsFact::Settled
        );
        assert_eq!(
            rooms_fact(Ok(rooms_reply(
                Some(false),
                Some(" 库 7997 欠一次房间重算 ")
            ))),
            RoomsFact::Pending("库 7997 欠一次房间重算".into())
        );
        // 服务端自己说判不了。
        assert_eq!(
            rooms_fact(Ok(rooms_reply(
                None,
                Some("构件不在任何生成单元里，房间归属无从计算")
            ))),
            RoomsFact::Unjudged("构件不在任何生成单元里，房间归属无从计算".into())
        );
        // 房间体制没就绪：`settled` 写什么都不作数。
        let mut not_ready = rooms_reply(Some(true), None);
        not_ready.status = Some("loading".into());
        not_ready.reason = Some("常驻房间模型还在装载".into());
        assert_eq!(
            rooms_fact(Ok(not_ready)),
            RoomsFact::Unjudged("房间体制未就绪：常驻房间模型还在装载".into())
        );
        // 答复不带口径的老构建：它说的「算完了」不作数。
        let mut old = rooms_reply(Some(true), None);
        old.caliber = None;
        assert_eq!(
            rooms_fact(Ok(old)),
            RoomsFact::Unjudged(ROOMS_OLD_CALIBER.into())
        );
        // 没有这条查询、选的是层级容器：判不了。
        assert_eq!(
            rooms_fact(Err(api_error(
                model_update_api::ROUTE_MISSING,
                "HTTP 404: "
            ))),
            RoomsFact::Unjudged(ROOMS_NO_ROUTE.into())
        );
        assert_eq!(
            rooms_fact(Err(api_error(
                "container",
                "ZONE 是层级容器，范围太大，不答房间归属"
            ))),
            RoomsFact::Unjudged("ZONE 是层级容器，范围太大，不答房间归属".into())
        );
        // 连不上、服务端查不到这个构件、解不出：没查成。
        assert_eq!(
            rooms_fact(Err(api_error("timeout", "io: Connection refused"))),
            RoomsFact::Failed("连不上模型服务，或请求超时（io: Connection refused）".into())
        );
        assert!(matches!(
            rooms_fact(Err(api_error("not_found", "构件不存在"))),
            RoomsFact::Failed(_)
        ));
        assert!(matches!(
            rooms_fact(Err(anyhow::anyhow!("解析响应失败"))),
            RoomsFact::Failed(_)
        ));
    }

    /// 房间那一问落在哪一档：答了（含带错误码的拒绝）、没有这条路由、没问成。
    #[test]
    fn rooms_route_is_read_off_the_reply() {
        assert_eq!(
            RoomsRoute::of(&Ok(rooms_reply(Some(true), None))),
            RoomsRoute::Answered
        );
        assert_eq!(
            RoomsRoute::of(&Err(api_error("container", "ZONE 是层级容器"))),
            RoomsRoute::Answered
        );
        assert_eq!(
            RoomsRoute::of(&Err(api_error(
                model_update_api::ROUTE_MISSING,
                "HTTP 404: "
            ))),
            RoomsRoute::Missing
        );
        assert_eq!(
            RoomsRoute::of(&Err(api_error("timeout", "io: Connection refused"))),
            RoomsRoute::Failed
        );
        assert_eq!(
            RoomsRoute::of(&Err(anyhow::anyhow!("解析响应失败"))),
            RoomsRoute::Failed
        );
    }

    /// 房间归属那一问同理：同一次检查里别的元素问到了，个别元素得到的「没有这条查询」按没查成算（要拦）；
    /// 全都没有才是判不了、只提醒。
    #[test]
    fn a_missing_rooms_route_among_other_answers_is_a_failed_query() {
        let unjudged = || RoomsFact::Unjudged(ROOMS_NO_ROUTE.into());
        let with = |rooms: RoomsFact| -> anyhow::Result<NodeModelStatus> {
            Ok(NodeModelStatus {
                rooms,
                ..status(8000)
            })
        };
        let rooms_of = |facts: Vec<(RefU64, anyhow::Result<NodeModelStatus>)>| -> Vec<RoomsFact> {
            facts
                .into_iter()
                .map(|(_, result)| result.expect("节点状态查成了").rooms)
                .collect()
        };

        // 别的元素问到了：那一个「没有这条查询」按没查成算。
        let settled = settle_rooms_route(vec![
            (
                RefU64::from(1),
                with(RoomsFact::Settled),
                RoomsRoute::Answered,
            ),
            (RefU64::from(2), with(unjudged()), RoomsRoute::Missing),
        ]);
        assert_eq!(
            rooms_of(settled),
            vec![
                RoomsFact::Settled,
                RoomsFact::Failed(ROOMS_NO_ROUTE_THIS_TIME.into())
            ]
        );

        // 全都没有这条查询（老服务端），或别的元素只是没问成、没问：照旧判不了，只提醒。
        for other in [
            RoomsRoute::Missing,
            RoomsRoute::Failed,
            RoomsRoute::NotAsked,
        ] {
            let settled = settle_rooms_route(vec![
                (RefU64::from(1), with(unjudged()), other),
                (RefU64::from(2), with(unjudged()), RoomsRoute::Missing),
            ]);
            assert_eq!(rooms_of(settled)[1], unjudged(), "{other:?}");
        }
    }

    fn refused(refno: RefU64) -> Asked {
        (
            refno,
            Err(api_error("timeout", "io: Connection refused")),
            RoomsRoute::NotAsked,
        )
    }

    fn reached(refno: RefU64) -> Asked {
        (refno, Ok(status(8000)), RoomsRoute::NotAsked)
    }

    /// 跑一次分批检查，每个元素由 `answer` 作答。回：结果、一共问了几个元素、报过哪些进度。
    /// tokio 只在非 wasm 目标下是依赖，用到它的这几条跟着只在非 wasm 下编。
    #[cfg(not(target_arch = "wasm32"))]
    fn batches(
        refnos: &[RefU64],
        cancel: &AtomicBool,
        answer: impl Fn(RefU64) -> Asked,
    ) -> (Option<Vec<Asked>>, usize, Vec<(usize, usize)>) {
        let sent = std::cell::Cell::new(0_usize);
        let progress = std::cell::RefCell::new(Vec::new());
        let asked = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio 当前线程运行时")
            .block_on(ask_in_batches(
                refnos,
                |refno| {
                    sent.set(sent.get() + 1);
                    let answer = answer(refno);
                    async move { answer }
                },
                cancel,
                |done, total| progress.borrow_mut().push((done, total)),
            ));
        (asked, sent.get(), progress.into_inner())
    }

    /// 一批里一个都没问到才算够不着：有一个得到了答复（哪怕是带错误码的拒绝）就不算。
    #[test]
    fn a_batch_is_unreachable_only_when_nothing_was_reached() {
        let one = RefU64::from(1);
        let two = RefU64::from(2);
        assert!(batch_unreachable(&[refused(one), refused(two)]));
        assert!(!batch_unreachable(&[
            refused(one),
            (two, Ok(status(8000)), RoomsRoute::NotAsked)
        ]));
        assert!(!batch_unreachable(&[
            refused(one),
            (
                two,
                Err(api_error("REFNO_NOT_FOUND", "元素不存在")),
                RoomsRoute::NotAsked
            )
        ]));
        assert!(!batch_unreachable(&[]));
    }

    /// 元素不止一批时一批接一批问完，每问完一批、后面还有时报一次问到哪了；一批就问得完的没有进度可报。
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn checking_asks_batch_by_batch_and_reports_how_far_it_got() {
        let total = CHECK_CONCURRENCY * 3 + 2;
        let refnos: Vec<RefU64> = (1..=total as u64).map(RefU64).collect();
        let (asked, sent, progress) = batches(&refnos, &AtomicBool::new(false), reached);
        let asked = asked.expect("没人作废这一次");
        assert_eq!(sent, total);
        assert_eq!(
            asked.iter().map(|(refno, _, _)| *refno).collect::<Vec<_>>(),
            refnos,
            "一个不少，顺序与问的顺序一致"
        );
        assert!(asked.iter().all(|(_, result, _)| result.is_ok()));
        assert_eq!(
            progress,
            [
                (CHECK_CONCURRENCY, total),
                (CHECK_CONCURRENCY * 2, total),
                (CHECK_CONCURRENCY * 3, total)
            ]
        );

        let (asked, sent, progress) = batches(
            &refnos[..CHECK_CONCURRENCY],
            &AtomicBool::new(false),
            reached,
        );
        assert_eq!(asked.map(|asked| asked.len()), Some(CHECK_CONCURRENCY));
        assert_eq!(sent, CHECK_CONCURRENCY);
        assert!(progress.is_empty(), "一批问完，没有中途");
    }

    /// 模型服务够不着时不一批批去等超时：第一批一个都没问到，后面的批次就不再发，没问的按没查成回。
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn checking_stops_asking_after_a_batch_that_reached_nothing() {
        let total = CHECK_CONCURRENCY * 3 + 2;
        let refnos: Vec<RefU64> = (1..=total as u64).map(RefU64).collect();
        let (asked, sent, progress) = batches(&refnos, &AtomicBool::new(false), refused);
        let asked = asked.expect("够不着也要回一份结果");
        assert_eq!(sent, CHECK_CONCURRENCY, "第一批之后不再发");
        assert!(progress.is_empty());
        assert_eq!(
            asked.iter().map(|(refno, _, _)| *refno).collect::<Vec<_>>(),
            refnos,
            "一个不少，顺序与问的顺序一致"
        );
        let Outcome::Checked { elements, .. } =
            outcome_of(settle_rooms_route(asked), "12:00:00".into())
        else {
            panic!("够不着是没查成，不是不支持");
        };
        assert!(
            elements
                .iter()
                .all(|element| matches!(element.fact, ElementFact::Failed(_)))
        );
        assert!(
            matches!(&elements[total - 1].fact, ElementFact::Failed(reason) if reason.contains("没有再发")),
            "{:?}",
            elements[total - 1].fact
        );

        // 问到一半才够不着：前面问到的照算，那一批之后不再发。
        let (asked, sent, _) = batches(&refnos, &AtomicBool::new(false), |refno| {
            if refnos[..CHECK_CONCURRENCY].contains(&refno) {
                reached(refno)
            } else {
                refused(refno)
            }
        });
        let asked = asked.expect("够不着也要回一份结果");
        assert_eq!(sent, CHECK_CONCURRENCY * 2);
        assert_eq!(asked.len(), total);
        assert_eq!(
            asked.iter().filter(|(_, result, _)| result.is_ok()).count(),
            CHECK_CONCURRENCY
        );
    }

    /// 窗口不再等这一次检查（增删了元素、关了窗）：已经发出去的那一批问完为止，后面的不再发，也不回结果。
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_dropped_check_stops_asking() {
        let total = CHECK_CONCURRENCY * 3 + 2;
        let refnos: Vec<RefU64> = (1..=total as u64).map(RefU64).collect();

        // 第二批发出去的时候被作废。
        let cancel = AtomicBool::new(false);
        let (asked, sent, progress) = batches(&refnos, &cancel, |refno| {
            if refno == refnos[CHECK_CONCURRENCY] {
                cancel.store(true, Ordering::Relaxed);
            }
            reached(refno)
        });
        assert!(asked.is_none());
        assert_eq!(
            sent,
            CHECK_CONCURRENCY * 2,
            "在途的那一批问完，第三批不再发"
        );
        assert_eq!(progress, [(CHECK_CONCURRENCY, total)]);

        // 还没开始问就已经作废：一个都不发。
        let (asked, sent, _) = batches(&refnos, &AtomicBool::new(true), reached);
        assert!(asked.is_none());
        assert_eq!(sent, 0);
    }

    #[test]
    fn an_unsent_check_still_answers() {
        let Outcome::Checked { elements, .. } = unsent(vec![RefU64::from(7)], WORKER_DOWN) else {
            panic!("该是一次有回音的检查");
        };
        assert!(matches!(&elements[0].fact, ElementFact::Failed(reason) if reason == WORKER_DOWN));
    }

    /// 手动实测：对一台模型服务把一份参考号清单查一遍，量一次检查要多久（GitHub #21）。走的是界面用的同一段请求代码，
    /// 只发只读的 GET，不排任务。
    ///
    /// - `PLANT_TEST_CHECK_BASE`：模型服务地址，如 `http://127.0.0.1:8422`。
    /// - `PLANT_TEST_CHECK_REFNOS`：一个文本文件，一行一个参考号。
    /// - `PLANT_TEST_CHECK_PROJECT` / `_MDB` / `_NAMESPACE`：身份三格，不给就不带。
    ///
    /// `cargo test -p rs-plant check_timing_live -- --ignored --nocapture`
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "手动实测：要一台模型服务与 PLANT_TEST_CHECK_* 环境变量，用 --ignored --nocapture 显式跑"]
    fn check_timing_live() {
        let env = |key: &str| std::env::var(key).unwrap_or_default();
        let base = env("PLANT_TEST_CHECK_BASE");
        let list = env("PLANT_TEST_CHECK_REFNOS");
        assert!(
            !base.is_empty() && !list.is_empty(),
            "先设 PLANT_TEST_CHECK_BASE 与 PLANT_TEST_CHECK_REFNOS"
        );
        let refnos: Vec<RefU64> = std::fs::read_to_string(&list)
            .expect("读参考号清单")
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| {
                line.parse()
                    .unwrap_or_else(|_| panic!("`{line}` 不是参考号"))
            })
            .collect();

        let progress = std::cell::Cell::new(0_usize);
        let started = std::time::Instant::now();
        let evt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio 当前线程运行时")
            .block_on(handle(
                Req::Check {
                    epoch: 1,
                    cancel: Arc::default(),
                    base: base.trim_end_matches('/').to_owned(),
                    project: env("PLANT_TEST_CHECK_PROJECT"),
                    mdb: env("PLANT_TEST_CHECK_MDB"),
                    namespace: env("PLANT_TEST_CHECK_NAMESPACE"),
                    refnos: refnos.clone(),
                },
                |_| progress.set(progress.get() + 1),
            ));
        let elapsed = started.elapsed();

        let Some(Evt::Check { outcome, .. }) = evt else {
            panic!("没人作废这一次，该有一份结果");
        };
        let summary = match outcome {
            Outcome::Unsupported(reason) => format!("判不了（{reason}）"),
            Outcome::Checked { elements, .. } => {
                let (mut checked, mut gone, mut failed) = (0, 0, 0);
                // 数据追平的元素多问了一次房间归属（一个元素两次往返），按答复分四档数。
                let mut rooms = [0_usize; 4];
                for element in &elements {
                    match &element.fact {
                        ElementFact::Checked(status) => {
                            checked += 1;
                            match status.rooms {
                                RoomsFact::NotAsked => {}
                                RoomsFact::Settled => rooms[0] += 1,
                                RoomsFact::Pending(_) => rooms[1] += 1,
                                RoomsFact::Unjudged(_) => rooms[2] += 1,
                                RoomsFact::Failed(_) => rooms[3] += 1,
                            }
                        }
                        ElementFact::Gone => gone += 1,
                        ElementFact::Failed(_) => failed += 1,
                    }
                }
                format!(
                    "查到 {checked} 个、文件里已没有 {gone} 个、没查成 {failed} 个；房间归属另问了 {} 个（算完 {}、没算完 {}、判不了 {}、没查成 {}）",
                    rooms.iter().sum::<usize>(),
                    rooms[0],
                    rooms[1],
                    rooms[2],
                    rooms[3]
                )
            }
        };
        println!(
            "{} 个元素：{:.2} 秒，中途报了 {} 次进度；{summary}",
            refnos.len(),
            elapsed.as_secs_f64(),
            progress.get()
        );
    }
}
