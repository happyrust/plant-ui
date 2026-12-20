//! 登录凭证只发给签发它的数据服务。模型写操作每次换取项目限定的短期凭证。
use crate::{data_publish_api as auth, model_update_api};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::time::Duration;

async fn post(url: String, body: Value, token: Option<&str>) -> Result<Value> {
    let body_is_edit_check = body.get("action").and_then(Value::as_str)==Some("room_assignment");
    let mut request = ehttp::Request::post(url, serde_json::to_vec(&body)?);
    request.headers = ehttp::Headers::new(&[("Content-Type", "application/json")]);
    if let Some(token) = token {
        request
            .headers
            .insert("authorization", format!("Bearer {token}"));
    }
    request.timeout = Some(Duration::from_secs(50));
    let reply = crate::http::fetch(request)
        .await
        .map_err(|_| anyhow::anyhow!("无法连接授权服务，请检查连接后重试"))?;
    let data: Value = serde_json::from_slice(&reply.bytes).unwrap_or(Value::Null);
    if !reply.ok {
        if reply.status==403 && body_is_edit_check {
            bail!("没有目标 SITE 的写权限");
        }
        let default = match reply.status {
            401 => "请通过普华登录授权后重试",
            403 => "没有目标 SITE 的写权限",
            409 => "操作范围已变化，请重新选择",
            410 => "配对码已过期，请重新发起授权",
            _ => "无法检查权限，请检查服务版本与授权配置",
        };
        bail!("{}", data["message"].as_str().unwrap_or(default));
    }
    Ok(data)
}

async fn ticket(base: &str) -> Result<String> {
    ensure!(
        base.trim_end_matches('/') == model_update_api::base_url(),
        "模型服务已切换，请重试"
    );
    let data = auth::base_url();
    let access =
        auth::auth_token().ok_or_else(|| anyhow::anyhow!("写入需要普华授权，请在账号菜单登录"))?;
    let reply = post(
        format!("{data}/auth/model-ticket"),
        json!({}),
        Some(&access),
    )
    .await?;
    ensure!(
        auth::auth_token().as_deref() == Some(access.as_str())
            && data == auth::base_url()
            && base.trim_end_matches('/') == model_update_api::base_url(),
        "登录状态已变化，请重试"
    );
    Ok(reply["ticket"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("登录凭据无效"))?
        .to_owned())
}

pub fn requires_ticket(path: &str) -> bool {
    let path = path.split('?').next().unwrap_or_default();
    matches!(
        path,
        "/api/v1/model/write-batch"
            | "/api/v1/update/execute-batch"
            | "/api/v1/queue/pause"
            | "/api/v1/queue/resume"
            | "/api/v1/rooms/assignments/preview"
            | "/api/v1/rooms/assignments/apply"
            | "/api/v1/rooms/assignments/revert"
            | "/api/v1/rooms/assignments/review"
            | "/api/v1/rooms/rebuild"
            | "/api/v1/pbs/rebuild"
            | "/api/v1/node/data-ingest"
            | "/api/v1/update/execute"
            | "/api/v1/update/pending-units/retry"
            | "/api/v1/model/generate"
            | "/api/v1/model/ensure"
            | "/api/v1/model/subtree"
            | "/api/v1/element/ensure"
    ) || (path.starts_with("/api/v1/dbnums/")
        && (path.ends_with("/model") || path.ends_with("/model/rebuild")))
}
pub async fn attach(base: &str, path: &str, request: &mut ehttp::Request) -> Result<()> {
    if requires_ticket(path) {
        let t = ticket(base).await?;
        request
            .headers
            .insert("authorization", format!("Bearer {t}"));
    }
    Ok(())
}
async fn preflight(base: &str, scope: Value) -> Result<()> {
    let t = ticket(base).await?;
    let answer = post(format!("{base}/api/v1/site-access/check"), scope, Some(&t)).await?;
    ensure!(
        answer.get("allowed") == Some(&Value::Bool(true)),
        "没有目标 SITE 的写权限"
    );
    Ok(())
}
pub(crate) async fn check_room_edit(refs: &[aios_core::RefU64], identity: &crate::spatial_api::Identity) -> Result<()> {
    let id = refs.first().copied().ok_or_else(|| anyhow::anyhow!("请选择构件"))?;
    if auth::auth_token().is_none() { bail!("请先登录普华账号"); }
    let base = model_update_api::base_url();
    let ids: Vec<_> = refs.iter().map(ToString::to_string).collect();
    let t = ticket(&base).await.map_err(|_|anyhow::anyhow!("登录授权不可用，请重新登录"))?;
    let result=post(format!("{base}/api/v1/site-access/check"),json!({"action":"room_assignment","scope":"elements","refnos":ids}),Some(&t)).await;
    match result {
        Ok(v) if v.get("allowed")==Some(&Value::Bool(true))=>{}
        Ok(_)=>bail!("没有 SITE 写权限"),
        Err(e) if e.to_string()=="没有目标 SITE 的写权限"=>bail!("没有 SITE 写权限"),
        Err(_)=>bail!("权限检查未完成，请稍后重试"),
    }
    crate::room_assignment::can_edit(&base,id,identity).await
}

pub async fn check_publish(
    refs: Vec<String>,
    deletes: &[String],
    names: Vec<String>,
) -> Result<()> {
    preflight(&model_update_api::base_url(),json!({"action":"publish","scope":"elements","refnos":refs,"delete_refnos":deletes,"names":names})).await
}

pub enum PairAction {
    Begin,
    Confirm(String),
    Claim { code: String, secret: String },
    Logout(Option<String>),
}
pub enum PairReply {
    Code {
        code: String,
        secret: String,
        project: String,
        mdb: String,
        namespace: String,
    },
    Pending,
    Approved,
    SignedIn(String),
    SignedOut,
}
fn field(v: &Value, k: &str) -> Result<String> {
    v[k].as_str()
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("授权服务返回的数据不完整"))
}
pub async fn pair(base: &str, action: PairAction) -> Result<PairReply> {
    let base = base.trim_end_matches('/');
    ensure!(base == auth::base_url(), "数据服务已切换");
    Ok(match action {
        PairAction::Begin => {
            let data = post(format!("{base}/auth/pair/begin"), json!({}), None).await?;
            PairReply::Code {
                code: field(&data, "code")?,
                secret: field(&data, "secret")?,
                project: field(&data, "project")?,
                mdb: field(&data, "mdb")?,
                namespace: field(&data, "namespace")?,
            }
        }
        PairAction::Claim { code, secret } => {
            let data = post(
                format!("{base}/auth/pair/claim"),
                json!({"code":code,"secret":secret}),
                None,
            )
            .await?;
            if data["pending"] == true {
                PairReply::Pending
            } else {
                PairReply::SignedIn(field(&data, "access_token")?)
            }
        }
        PairAction::Confirm(code) => {
            let data = post(
                format!("{base}/auth/pair/confirm"),
                json!({"code":code.trim()}),
                auth::auth_token().as_deref(),
            )
            .await?;
            ensure!(data["approved"] == true, "未完成授权");
            PairReply::Approved
        }
        PairAction::Logout(token) => {
            if let Some(token) = token {
                post(format!("{base}/auth/logout"), json!({}), Some(&token)).await?;
            }
            PairReply::SignedOut
        }
    })
}
#[derive(Default)]
pub struct Pairing {
    pub open: bool,
    pub epoch: u64,
    pub busy: bool,
    code: String,
    secret: String,
    notice: String,
    retry: Option<web_time::Instant>,
}
impl crate::App {
    pub(crate) fn start_pair_action(&mut self, action: PairAction) {
        let p = &mut self.pairing;
        p.busy = true;
        p.epoch = p.epoch.wrapping_add(1);
        p.retry = None;
        if self
            .bridge
            .req
            .send(crate::data::Req::Pair(
                p.epoch,
                self.data_api_url.clone(),
                action,
            ))
            .is_err()
        {
            p.busy = false;
            p.notice = "授权服务未连接".into();
        }
    }
    pub(crate) fn pair_result(&mut self, epoch: u64, result: Result<PairReply>) {
        let p = &mut self.pairing;
        if p.epoch != epoch {
            return;
        }
        p.busy = false;
        match result {
            Err(e) => {
                p.notice = e.to_string();
                p.secret.clear();
            }
            Ok(PairReply::Code {
                code,
                secret,
                project,
                mdb,
                namespace,
            }) => {
                if self.vm.project.trim() != project.trim()
                    || self.namespace.trim() != namespace.trim()
                    || self.mdb.trim().trim_start_matches('/') != mdb.trim().trim_start_matches('/')
                {
                    p.notice = "登录项目和当前数据源不一致，请检查接入点".into();
                    return;
                }
                p.code = code;
                p.secret = secret;
                p.notice = "在普华登录的网页账号菜单中确认配对，三分钟内有效。".into();
                p.retry = Some(web_time::Instant::now() + Duration::from_secs(2));
            }
            Ok(PairReply::Pending) => {
                p.retry = Some(web_time::Instant::now() + Duration::from_secs(2))
            }
            Ok(PairReply::Approved) => {
                p.code.clear();
                p.notice = "已授权指定的桌面端".into();
            }
            Ok(PairReply::SignedIn(token)) => {
                auth::set_auth_token(Some(token));
                p.reset();
                self.vm.account_loading = false;
                self.request_account();
            }
            Ok(PairReply::SignedOut) => p.notice = "已退出登录".into(),
        }
    }
    pub(crate) fn show_pairing(&mut self, ctx: &egui::Context) {
        let p = &mut self.pairing;
        if !p.open {
            return;
        }
        let mut open = true;
        let mut action = None;
        egui::Window::new("普华登录授权")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label(format!(
                    "{}  ·  {}  ·  {}",
                    self.vm.project, self.mdb, self.vm.user
                ));
                if cfg!(target_arch = "wasm32") {
                    ui.label("请输入本人桌面端显示的配对码，确认后该设备将获得当前账号权限。");
                    ui.text_edit_singleline(&mut p.code);
                    if ui
                        .add_enabled(
                            !p.busy && p.code.trim().len() == 12,
                            egui::Button::new("确认授权此设备"),
                        )
                        .clicked()
                    {
                        action = Some(PairAction::Confirm(p.code.clone()));
                    }
                } else {
                    if !p.secret.is_empty() {
                        ui.horizontal(|ui| {
                            ui.monospace(&p.code);
                            if ui.button("复制配对码").clicked() {
                                ctx.copy_text(p.code.clone());
                            }
                        });
                    } else if ui
                        .add_enabled(!p.busy, egui::Button::new("获取桌面配对码"))
                        .clicked()
                    {
                        action = Some(PairAction::Begin);
                    }
                }
                ui.label(&p.notice);
                if p.busy {
                    ui.spinner();
                }
                if auth::auth_token().is_some() && ui.button("退出登录").clicked() {
                    action = Some(PairAction::Logout(auth::auth_token()));
                }
            });
        if !open {
            p.reset();
            return;
        }
        if action.is_none()
            && let Some(at) = p.retry
        {
            let now = web_time::Instant::now();
            if at <= now {
                action = Some(PairAction::Claim {
                    code: p.code.clone(),
                    secret: p.secret.clone(),
                });
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
        if let Some(action) = action {
            if matches!(&action, PairAction::Logout(_)) {
                p.reset();
                auth::set_auth_token(None);
                self.vm.account_epoch = self.vm.account_epoch.wrapping_add(1);
                self.vm.account_loading = false;
                self.clear_account();
            }
            self.start_pair_action(action);
        }
    }
}
impl Pairing {
    pub fn reset(&mut self) {
        *self = Self {
            epoch: self.epoch.wrapping_add(1),
            ..Default::default()
        };
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn displayed_geometry_and_previews_never_request_tickets() {
        for p in [
            "model/lines",
            "model/records",
            "update/preview",
            "rooms/rule/preview",
            "element/attributes",
            "query",
        ] {
            assert!(!super::requires_ticket(&format!("/api/v1/{p}")));
        }
        for p in [
            "model/write-batch",
            "update/execute-batch",
            "model/subtree?refno=1",
            "model/generate",
            "model/ensure",
            "dbnums/8000/model",
            "dbnums/8000/model/rebuild",
            "pbs/rebuild",
            "rooms/rebuild",
            "queue/resume",
            "node/data-ingest",
            "update/execute",
        ] {
            assert!(super::requires_ticket(&format!("/api/v1/{p}")));
        }
    }
}
