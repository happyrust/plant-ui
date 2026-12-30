use super::*;
use crate::data_publish_api as auth;
use dimensions::Document;
use exchange::{Command, State};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Debug)]
pub(crate) struct Job {
    pub generation: u64,
    pub cancel: Arc<AtomicBool>,
    pub origin: String,
    pub actor: String,
    pub scope: Value,
    pub op: Op,
}
#[derive(Debug)]
pub(crate) enum Op {
    Load(String),
    Confirm { payload: Value, node: String },
    Favorites(Option<(u64, String)>),
    Formal(Value),
    CancelRun(String),
    Handoff(String, u64, String),
}

pub(crate) enum ResultData {
    Opened(Box<State>),
    Saved(Value),
    Favorites(u64, Vec<Value>),
    Run(String, String),
    Handoff(String),
}
#[derive(Debug)]
pub(crate) enum Failure {
    Conflict,
    Other(String),
}
impl From<String> for Failure {
    fn from(value: String) -> Self {
        Self::Other(value)
    }
}
impl From<&str> for Failure {
    fn from(value: &str) -> Self {
        Self::Other(value.into())
    }
}
type Outcome<T> = Result<T, Failure>;

fn require(v: &Value, k: &str) -> Result<String, String> {
    v[k].as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("校审缺少 {k}"))
}

fn allowed(task: &Value, actor: &str) -> bool {
    let owner = match task["currentNode"].as_str() {
        Some("sj") => &task["requesterId"],
        Some("jd")
            if task["checkerId"]
                .as_str()
                .is_none_or(|s| s.trim().is_empty()) =>
        {
            &task["reviewerId"]
        }
        Some("jd") => &task["checkerId"],
        Some("sh" | "pz") => &task["approverId"],
        _ => return false,
    };
    !actor.is_empty()
        && owner.as_str().is_some_and(|s| s.trim() == actor)
        && task["status"].as_str().is_some_and(|v| {
            !v.is_empty()
                && !matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "approved" | "cancelled"
                )
        })
}
fn doc_id(form: &str) -> String {
    format!("dimension-document:form:{form}")
}
fn open(task: &Value, rows: &Value, scope: &Value, actor: &str) -> Result<State, String> {
    let task_id = require(task, "id")?;
    let node = require(task, "currentNode")?;
    let form = require(task, "formId")?;
    if task
        .get("modelName")
        .and_then(Value::as_str)
        .is_some_and(|name| !name.is_empty() && scope[0] != name)
    {
        return Err("任务模型与当前工程不一致".into());
    }
    let mut slot = None;
    let mut version = 0;
    let mut remote = None;
    let mut evidence = vec![];
    let mut can_save = allowed(task, actor);
    for r in rows.as_array().ok_or("校审记录列表缺失")? {
        if r["taskId"] != task_id || r["formId"] != form {
            return Err("校审返回了其他任务或单据".into());
        }
        let ctx = &r["modelContext"];
        if !ctx.is_null()
            && (ctx["project"] != scope[0]
                || ctx["taskId"] != task_id
                || ctx["formId"] != form
                || ctx["node"] != r["currentNode"]
                || ctx["schemaVersion"] != 1
                || !ctx["comparison"].is_null()
                || !ctx["dbnum"].is_null()
                || ctx.get("plantScope").is_some_and(|v| v != scope))
        {
            return Err("版本比较、指定库或跨工程记录，请先在 Web 恢复对应版本".into());
        }
        if r["operatorId"] == actor && r["currentNode"] == node && slot.replace(r.clone()).is_some()
        {
            return Err("同节点有重复的个人记录，禁止覆盖".into());
        }
        if let Some(items) = r["measurements"].as_array() {
            evidence.extend(items.iter().cloned())
        }
        let n = r["dimensionDocumentVersion"].as_u64().unwrap_or(0);
        if n > 9007199254740990 || n > 0 && r["dimensionDocument"].is_null() {
            return Err("尺寸文档版本或内容缺失".into());
        }
        if !r["dimensionDocument"].is_null() && n >= version {
            let document = Document::parse(r["dimensionDocument"].clone())?;
            if document.document_id != doc_id(&form)
                || remote
                    .as_ref()
                    .is_some_and(|old| n == version && old != &document)
            {
                return Err("同版本尺寸冲突或文档号不符".into());
            }
            if r["dimensionDocument"]["schemaVersion"] == 2
                && !exchange::same_wire(
                    &serde_json::to_value(&document).map_err(|e| e.to_string())?,
                    &r["dimensionDocument"],
                )
            {
                can_save = false
            }
            version = n;
            remote = Some(document);
        }
    }
    let revision = slot
        .as_ref()
        .map(|r| require(r, "recordRevision"))
        .transpose()?;
    let mut snapshot=slot.unwrap_or_else(||json!({"taskId":task_id,"formId":form,"annotations":[],"cloudAnnotations":[],"rectAnnotations":[],"obbAnnotations":[],"measurements":[],"note":"","type":"batch"}));
    for k in [
        "annotations",
        "cloudAnnotations",
        "rectAnnotations",
        "obbAnnotations",
        "measurements",
    ] {
        if !snapshot[k].is_array() {
            return Err(format!("缺少 {k}，禁止覆盖"));
        }
    }
    if snapshot["modelContext"].is_null() {
        snapshot["modelContext"] = json!({"schemaVersion":1,"taskId":task_id,"formId":form,"node":node,"project":scope[0],"comparison":null,"dbnum":null,"plantScope":scope});
    }
    let summary = format!(
        "{} · {node} · 单据 {form} · 云端尺寸 v{version} · {} 条测量",
        task["title"].as_str().unwrap_or(&task_id),
        evidence.len()
    );
    Ok(State {
        task: task_id,
        node,
        form,
        summary,
        version,
        can_save,
        remote,
        revision,
        snapshot: Some(snapshot),
        evidence,
        ..Default::default()
    })
}
fn make_payload(s: &Session, scope: &Value) -> Result<Value, String> {
    let x = &s.exchange;
    if x.conflict || !x.can_save || x.pending.is_some() || x.task.is_empty() {
        return Err("未获取写权限或基线已失效，请重读任务".into());
    }
    let ed = &s.dimensions;
    if ed.edit.is_some() || ed.recovery.is_some() || ed.blocked || ed.actor.is_empty() {
        return Err("请先处理尺寸草稿和保存异常".into());
    }
    let mut v = exchange::export(s, scope.clone())?;
    if v["modelContext"]["project"] != scope[0]
        || v["modelContext"]["node"] != x.node
        || v["modelContext"]["taskId"] != x.task
        || v["modelContext"]["formId"] != x.form
    {
        return Err("校审范围已变更，未提交".into());
    }
    let mut doc = ed.local.document.clone();
    doc.document_id = doc_id(&x.form);
    if let Some(base) = &x.remote {
        let mut merged = base.clone();
        for row in &doc.records {
            if let Some(prev) = merged.records.iter_mut().find(|r| r.id == row.id) {
                if row.author_id != ed.actor
                    && prev.author_id == row.author_id
                    && row.validity == dimensions::Validity::Invalid
                {
                    continue;
                }
                if row != prev {
                    if !x.linked
                        || prev.author_id != ed.actor
                        || prev.author_id != row.author_id
                        || prev.author_role != row.author_role
                        || prev.created_at != row.created_at
                    {
                        return Err(
                            "有同号尺寸冲突，或试图修改其他作者的尺寸。请先恢复云端。".into()
                        );
                    }
                    *prev = row.clone()
                }
            } else {
                if row.author_id != ed.actor {
                    return Err("不能代其他作者新建尺寸".into());
                }
                merged.records.push(row.clone())
            }
        }
        if x.linked {
            merged
                .records
                .retain(|r| r.author_id != ed.actor || doc.records.iter().any(|d| d.id == r.id))
        }
        doc = merged
    } else if doc.records.iter().any(|r| r.author_id != ed.actor) {
        return Err("不能将别人的尺寸写入新单据".into());
    }
    if doc
        .records
        .iter()
        .any(|r| r.validity == dimensions::Validity::Invalid && r.author_id == ed.actor)
    {
        return Err("存在待重绑尺寸，未提交".into());
    }
    v["dimensionDocument"] = serde_json::to_value(doc).map_err(|e| e.to_string())?;
    v["dimensionDocumentBaseVersion"] = x.version.into();
    if let Some(rev) = &x.revision {
        v["recordBaseRevision"] = rev.clone().into()
    }
    v["taskId"] = x.task.clone().into();
    v["formId"] = x.form.clone().into();
    for k in [
        "id",
        "currentNode",
        "operatorId",
        "confirmedAt",
        "dimensionDocumentVersion",
        "recordRevision",
        "plantScope",
    ] {
        v.as_object_mut().unwrap().remove(k);
    }
    Ok(v)
}

fn verify_receipt(v: &Value, body: &Value, actor: &str, node: &str) -> Result<(), String> {
    let n = v["dimensionDocumentVersion"]
        .as_u64()
        .ok_or("回执缺少尺寸版本")?;
    let before = body["dimensionDocumentBaseVersion"]
        .as_u64()
        .ok_or("缺少原版本")?;
    require(v, "recordRevision")?;
    if v["operatorId"] != actor
        || v["currentNode"] != node
        || v["recordRevision"] == body["recordBaseRevision"]
        || n < before
        || n > before + 1
        || n == 0
        || [
            "taskId",
            "formId",
            "measurements",
            "annotations",
            "cloudAnnotations",
            "rectAnnotations",
            "obbAnnotations",
            "note",
            "modelContext",
            "clearanceSnapshot",
            "dimensionDocument",
        ]
        .iter()
        .any(|&k| !exchange::same_wire(&v[k], &body[k]))
    {
        return Err("保存回执与提交不符，请备份并重开核实".into());
    }
    Ok(())
}
fn favorites(v: &Value) -> Result<(u64, Vec<Value>), String> {
    let n = v["revision"]
        .as_u64()
        .filter(|n| *n < 9007199254740991)
        .ok_or("收藏版本无效")?;
    let raw = v["payload"]
        .as_str()
        .filter(|v| v.len() <= 524288)
        .ok_or("收藏超过 512 KiB")?;
    let items: Vec<Value> = serde_json::from_str(raw).map_err(|_| "收藏格式不正确")?;
    let mut ids = HashSet::new();
    if items.len() > 500
        || items.iter().any(|v| {
            require(v, "id").is_err()
                || !ids.insert(v["id"].as_str())
                || require(v, "kind").is_err()
                || require(v, "name").is_err()
                || !v["params"].is_string()
                || v.get("camera")
                    .is_some_and(|a| serde_json::from_value::<[f64; 9]>(a.clone()).is_err())
        })
    {
        return Err("收藏过多、编号重复或格式有误".into());
    }
    Ok((n, items))
}
impl Job {
    fn current(&self, base: &str) -> Result<(), String> {
        if self.cancel.load(Ordering::Acquire)
            || base.trim_end_matches('/') != self.origin
            || auth::access_generation() != self.generation
            || self.actor.is_empty()
        {
            return Err("账号或模型服务已切换".into());
        }
        Ok(())
    }
    fn ticket(&self) -> Result<String, String> {
        #[cfg(not(target_arch = "wasm32"))]
        if std::env::var("PLANT_REVIEW_ORIGIN").ok().as_deref() == Some(self.origin.as_str())
            && let Ok(v) = std::env::var("PLANT_REVIEW_TOKEN")
            && !v.trim().is_empty()
        {
            return Ok(v);
        }
        if self.origin == auth::base_url()
            && let Some(t) = auth::auth_token()
        {
            return Ok(t);
        }
        Err("缺少当前服务的校审凭据，不会向其他服务转发账号令牌".into())
    }
    async fn api(&self, token: &str, path: &str, data: Option<&Value>) -> Outcome<Value> {
        self.current(&model_update_api::base_url())?;
        let url = format!("{}{path}", self.origin);
        let mut req = if let Some(body) = data {
            let mut r =
                ehttp::Request::post(url, serde_json::to_vec(body).map_err(|e| e.to_string())?);
            r.headers = ehttp::Headers::new(&[("Content-Type", "application/json")]);
            r
        } else {
            ehttp::Request::get(url)
        };
        if path != "/api/v1/health" {
            req.headers
                .insert("Authorization", format!("Bearer {token}"));
        }
        req.timeout = Some(Duration::from_secs(15));
        let response = crate::http::fetch(req)
            .await
            .map_err(|_| "校审连接中断或超时，请先重读任务核对")?;
        self.current(&model_update_api::base_url())?;
        match response.status {
            409 => return Err(Failure::Conflict),
            401 | 403 => return Err("无校审权限或登录已过期".into()),
            503 => return Err("校审持久服务不可用，请核对 RocksDB，未转成本地确认".into()),
            200..=299 => (),
            status => return Err(format!("校审 HTTP {status}").into()),
        }
        let v: Value = serde_json::from_slice(&response.bytes).map_err(|_| "校审响应不是 JSON")?;
        if v["success"] == false {
            return Err("校审服务拒绝本次请求".into());
        }
        Ok(v)
    }
    async fn task(&self, token: &str, id: &str) -> Outcome<Value> {
        if id.is_empty()
            || id.len() > 160
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("任务编号格式不正确".into());
        }
        let mut v = self
            .api(token, &format!("/api/review/tasks/{id}"), None)
            .await?;
        if v["task"]["id"] != id {
            return Err("任务编号不符".into());
        }
        Ok(v["task"].take())
    }
    pub(super) async fn run(&self, base: &str, id: &Identity) -> Outcome<ResultData> {
        self.current(base)?;
        if self.scope != exchange::scope(&id.project, &id.mdb, &id.namespace)
            || [&id.project, &id.mdb, &id.namespace]
                .iter()
                .any(|s| s.trim().is_empty())
        {
            return Err("工程范围不完整或已切换".into());
        }
        let url = url::Url::parse(&self.origin).map_err(|_| "校审服务地址无效")?;
        if url.password().is_some()
            || !url.username().is_empty()
            || url.query().is_some()
            || url.fragment().is_some()
            || !(url.scheme() == "https"
                || url.scheme() == "http"
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
        {
            return Err("校审仅允许 HTTPS 或本机回环服务".into());
        }
        let token = self.ticket()?;
        let health = self.api(&token, "/api/v1/health", None).await?;
        if health["project"] != id.project
            || health["mdb"] != id.mdb
            || health["namespace"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| health["namespace"].as_u64().map(|n| n.to_string()))
                .as_deref()
                != Some(id.namespace.as_str())
        {
            return Err("服务工程、MDB 或命名空间与当前场景不符".into());
        }
        let verification = self
            .api(&token, "/api/auth/verify", Some(&json!({"token":token})))
            .await?;
        let claims = &verification["data"]["claims"];
        if verification["data"]["valid"] != true
            || claims["user_id"] != self.actor
            || claims["project_id"] != id.project
        {
            return Err("校审身份与当前工程或账号不一致".into());
        }
        match &self.op {
            Op::Formal(_) | Op::CancelRun(_) | Op::Handoff(..) => {
                if !matches!(
                    claims["role"].as_str(),
                    Some("admin" | "sj" | "jd" | "sh" | "pz")
                ) {
                    return Err("缺少有效校审角色，未提交正式批次或工单".into());
                }
                let mut body = json!({"project":id.project,"mdb":id.mdb,"namespace":id.namespace});
                let root = "/api/v1/rule-check";
                let path = match &self.op {
                    Op::Formal(request) => {
                        if claims["role"] != "admin" {
                            return Err("正式批次需要校审管理员授权".into());
                        }
                        body.as_object_mut()
                            .unwrap()
                            .extend(request.as_object().ok_or("校验参数无效")?.clone());
                        format!("{root}/runs")
                    }
                    Op::CancelRun(run) => {
                        if claims["role"] != "admin" {
                            return Err("取消正式批次需要管理员授权".into());
                        }
                        format!(
                            "{root}/runs/{}/cancel{}",
                            model_update_api::urlencode(run),
                            crate::spatial_api::query_string(&id.query())
                        )
                    }
                    Op::Handoff(run, seq, _) => {
                        body["create_waiver"] = false.into();
                        format!(
                            "{root}/findings/{}/{seq}/create-review-issue",
                            model_update_api::urlencode(run)
                        )
                    }
                    _ => unreachable!(),
                };
                let v = self.api(&token, &path, Some(&body)).await?;
                if let Op::Handoff(run, seq, fp) = &self.op {
                    if v["run_id"] != *run || v["seq"] != *seq || v["fingerprint"] != *fp {
                        return Err("违规工单回执不符，请重读".into());
                    }
                    return Ok(ResultData::Handoff(require(&v, "task_id")?));
                }
                let run = require(&v, "run_id")?;
                if matches!(&self.op,Op::CancelRun(old) if old!=&run)
                    || v["project"] != id.project
                    || v["mdb"] != id.mdb
                    || v["namespace"] != id.namespace
                    || v["durable"] != true
                {
                    return Err("批次回执与当前工程或持久状态不符，请先查历史".into());
                }
                Ok(ResultData::Run(run, require(&v, "status")?))
            }
            Op::Load(task) => {
                let data = self.task(&token, task).await?;
                let rows = self
                    .api(&token, &format!("/api/review/records/by-task/{task}"), None)
                    .await?;
                Ok(ResultData::Opened(Box::new(open(
                    &data,
                    &rows["records"],
                    &self.scope,
                    &self.actor,
                )?)))
            }
            Op::Confirm { payload, node } => {
                let data = self.task(&token, &require(payload, "taskId")?).await?;
                if !allowed(&data, &self.actor)
                    || data["currentNode"] != *node
                    || data["formId"] != payload["formId"]
                {
                    return Err("节点、权限或任务状态已经更改，请重读".into());
                }
                let mut v = self
                    .api(&token, "/api/review/records", Some(payload))
                    .await?;
                if v["success"] != true {
                    return Err("校审未确认保存".into());
                }
                verify_receipt(&v["record"], payload, &self.actor, node)?;
                Ok(ResultData::Saved(v["record"].take()))
            }
            Op::Favorites(input) => {
                let path = "/api/review/clearance-favorites";
                let scope = self.scope.to_string();
                let v = if let Some((revision, payload)) = input {
                    favorites(&json!({"revision":revision,"payload":payload}))?;
                    let v = self
                        .api(
                            &token,
                            path,
                            Some(&json!({"scope":scope,"revision":revision,"payload":payload})),
                        )
                        .await?;
                    if v["revision"] != revision + 1 || v["payload"] != *payload {
                        return Err("收藏保存回执错误".into());
                    }
                    v
                } else {
                    self.api(
                        &token,
                        &format!("{path}?scope={}", model_update_api::urlencode(&scope)),
                        None,
                    )
                    .await?
                };
                let (version, items) = favorites(&v)?;
                Ok(ResultData::Favorites(version, items))
            }
        }
    }
}

fn add_rows(s: &mut Session, rows: Vec<Record>) -> usize {
    let mut history = std::collections::HashMap::<_, Vec<_>>::new();
    for old in s
        .saved
        .records
        .iter()
        .filter(|r| r.status == Status::History)
    {
        history.entry(&old.detail).or_default().push(old);
    }
    let fresh: Vec<_> = rows
        .into_iter()
        .filter(|row| {
            !history.get(&row.detail).is_some_and(|matches| {
                matches.iter().any(|old| {
                    old.tool == row.tool
                        && old.method == row.method
                        && old.value == row.value
                        && old.points == row.points
                        && old.inputs == row.inputs
                        && old.versions == row.versions
                })
            })
        })
        .collect();
    let count = fresh.len();
    for row in fresh {
        s.retain(row);
    }
    count
}
fn backup(s: &Session, key: &str) -> Result<String, String> {
    let backup_key = format!(
        "{key}-backup-{}-{}",
        chrono::Utc::now().timestamp_millis(),
        token()
    );
    let raw=json!({"saved":s.saved,"dimensions":s.dimensions.local,"imported":s.exchange.imported,"review":s.exchange.snapshot}).to_string();
    if spatial_actions::store(&backup_key, None)?.is_some() {
        return Err("备份编号重复，请重试".into());
    }
    spatial_actions::store(&backup_key, Some(&raw))?;
    if spatial_actions::store(&backup_key, None)?.as_deref() != Some(raw.as_str()) {
        return Err("本机备份复读不符，未替换".into());
    }
    Ok(backup_key)
}
fn restore(s: &mut Session, key: &str, doc: Document, linked: bool) -> Result<String, String> {
    if s.dimensions.edit.is_some()
        || s.dimensions.recovery.is_some()
        || s.dimensions.blocked
        || s.dimensions.actor.is_empty()
    {
        return Err("请先处理本机草稿并确认登录".into());
    }
    let saved = backup(s, key)?;
    let mut local = dimensions::Local::new(journal::local_id(key));
    local.base_version = s.dimensions.local.base_version;
    local.next_id = s.dimensions.local.next_id;
    local.document.records = doc.records;
    let actor = s.dimensions.actor.clone();
    let base = s.dimensions.journal_base.clone();
    s.dimensions = Default::default();
    s.dimensions.actor = actor;
    s.dimensions.local = local;
    s.dimensions.journal_base = base;
    s.dimensions.changed();
    s.exchange.linked = linked;
    Ok(format!("已恢复，原文档备份为 {saved}"))
}
fn issue(s: &mut Session, id: u64, text: &str) -> Result<(), String> {
    let row = s
        .saved
        .records
        .iter()
        .find(|r| r.id == id && r.status == Status::Current)
        .ok_or("请先选择当前测量")?;
    let x = &mut s.exchange;
    if !x.can_save || x.conflict || text.trim().is_empty() || text.chars().count() > 500 {
        return Err("请核对校审权限，问题内容限 1 到 500 字".into());
    }
    let slot = x.snapshot.as_mut().ok_or("请先加载任务")?;
    let key = format!("measurement-{}-{}-{id}", x.node, s.dimensions.actor);
    let mut m = exchange::measurement(row, &s.saved.settings)?;
    let annotations = slot["annotations"].as_array_mut().ok_or("批注格式错误")?;
    if annotations.iter().any(|v| v["id"] == key) {
        return Err("此测量已关联问题，不重复创建".into());
    }
    let note = json!({"id":key,"authorId":s.dimensions.actor,"glyph":"!","refnos":row.inputs.iter().filter_map(|a|a.id().map(|v|v.to_slash_string())).collect::<Vec<_>>(),"text":text.trim(),"title":text.trim(),"description":text.trim(),"entityId":row.inputs[0].refno.replace('/',"_"),"worldPos":row.points[0].map(|n|n/1000.),"measurementId":m["id"],"createdAt":chrono::Utc::now().timestamp_millis(),"visible":true,"formId":x.form});
    annotations.push(note);
    m["sourceAnnotationId"] = key.into();
    m["sourceAnnotationType"] = "annotation".into();
    let measurements = slot["measurements"].as_array_mut().ok_or("测量格式错误")?;
    if let Some(old) = measurements.iter_mut().find(|r| r["id"] == m["id"]) {
        if ["origin", "target", "point", "corner"]
            .iter()
            .any(|&k| !exchange::same_wire(&old[k], &m[k]))
            || old.get("sourceAnnotationId").is_some()
        {
            slot["annotations"].as_array_mut().unwrap().pop();
            return Err("快照中存在其他同号测量或问题，未修改".into());
        }
        old["sourceAnnotationId"] = m["sourceAnnotationId"].take();
        old["sourceAnnotationType"] = m["sourceAnnotationType"].take();
    } else {
        measurements.push(m)
    }
    Ok(())
}

impl App {
    pub(super) fn review_action(&mut self, cmd: Command) -> Result<(), String> {
        let scope = exchange::scope(&self.vm.project, &self.mdb, &self.namespace);
        let s = &mut self.vm.measurement;
        if self.history.studio.is_some() {
            return Err("历史回放不允许写入或恢复当前测量".into());
        }
        if s.exchange.pending.is_some() {
            return Err("校审请求处理中，请勿重复提交".into());
        }
        let key = &self.survey.key;
        let history_only = matches!(&cmd, Command::ImportHistory(_));
        match cmd {
            Command::Backup => {
                let file = backup(s, key)?;
                s.exchange.message = format!("本机备份 {file}");
                return Ok(());
            }
            Command::Export => {
                let snap = exchange::web_export(s, scope, chrono::Utc::now().timestamp_millis())?;
                s.exchange.message = drawing::export(
                    "measurement",
                    "json",
                    "application/json",
                    snap.to_string().as_bytes(),
                )?;
                return Ok(());
            }
            Command::Import(raw) | Command::ImportHistory(raw) => {
                if raw.len() > 8 * 1024 * 1024 {
                    return Err("导入内容超过 8 MiB".into());
                }
                let v: Value = serde_json::from_str(&raw).map_err(|_| "JSON 格式错误")?;
                let rows = if history_only {
                    exchange::import_records(&v, &scope, true)?
                } else {
                    exchange::validate_snapshot(&v, &scope)?
                };
                if s.exchange.imported.as_ref().is_some_and(|old| old != &v) {
                    backup(s, key)?;
                }
                spatial_actions::store(&format!("{key}-web"), Some(&raw))?;
                let count = add_rows(s, rows);
                s.exchange.imported = Some(v);
                s.exchange.message =
                    format!("已导入 {count} 条历史读数，原始批注与扩展另存，未写云端");
                return Ok(());
            }
            Command::Restore => {
                let doc = s.exchange.remote.clone().ok_or("云端没有尺寸")?;
                let rows = exchange::records(
                    &s.exchange.snapshot.as_ref().ok_or("未加载任务")?["measurements"],
                )?;
                let saved = restore(s, key, doc, true)?;
                let count = add_rows(s, rows);
                s.exchange.message = format!("{saved}；另恢复 {count} 条个人测量");
                return Ok(());
            }
            Command::RestoreImport => {
                let v = s.exchange.imported.as_ref().ok_or("尚未导入")?;
                if v["plantScope"] != scope {
                    return Err("未核实工程范围的文件只能作为历史读数，不得恢复尺寸。".into());
                }
                let doc = Document::parse(v["dimensionDocument"].clone())?;
                s.exchange.message = restore(s, key, doc, false)?;
                return Ok(());
            }
            Command::Issue(id, text) => {
                issue(s, id, &text)?;
                s.exchange.message = "问题已加入待确认快照，确认后才写入校审".into();
                return Ok(());
            }
            Command::UseFavorite(i) => {
                let v = s.exchange.favorites.get(i).ok_or("收藏不存在")?;
                if v["kind"] != "plant-ui-engineering" {
                    return Err("此收藏属于其他工作台，未应用".into());
                }
                let data: Value =
                    serde_json::from_str(&require(v, "params")?).map_err(|_| "参数无效")?;
                let spec: eng::Spec =
                    serde_json::from_value(data["spec"].clone()).map_err(|_| "净空参数无效")?;
                let pose: Option<plant_ui::CameraPose> =
                    serde_json::from_value(data["camera"].clone()).map_err(|_| "视角无效")?;
                if let Some(p) = pose {
                    if !p.position.iter().chain(&p.focus).all(|x| x.is_finite())
                        || (glam::Quat::from_array(p.rotation).length() - 1.).abs() > 0.001
                        || p.ortho_height.is_some_and(|x| x <= 0. || !x.is_finite())
                    {
                        return Err("收藏视角无效".into());
                    }
                    self.view3d_commands.push(plant_ui::Cmd::RestoreCamera(p));
                }
                s.enter(None, false, false);
                s.engineering.spec = spec;
                s.panel = Some(Panel::Engineering);
                s.info = "已恢复参数和视角，需按当前模型重新检查".into();
                return Ok(());
            }
            _ => (),
        }
        if self.read_face == ReadFaceKind::Store
            || !self.vm.user_profile.authenticated
            || s.dimensions.actor.is_empty()
        {
            return Err("校审需要模型服务与有效登录".into());
        }
        let op = match cmd {
            Command::Load(task) => {
                if !s.exchange.task.is_empty() {
                    backup(s, key)?;
                }
                Op::Load(task.trim().to_owned())
            }
            Command::Confirm => Op::Confirm {
                payload: make_payload(s, &scope)?,
                node: s.exchange.node.clone(),
            },
            Command::Formal(spec) => {
                if s.panel != Some(Panel::Engineering)
                    || s.engineering.spec != *spec
                    || s.busy
                    || s.exchange.run.is_some()
                {
                    return Err("范围已切换或有未核实的批次，请先查阅历史".into());
                }
                Op::Formal(engineering::rules::formal_body(&spec)?)
            }
            Command::CancelRun(run) if s.exchange.run.as_ref() == Some(&run) => Op::CancelRun(run),
            Command::Handoff(run, seq, fp) => {
                let rep = s.engineering.report.as_ref().ok_or("请先读取归档批次")?;
                let data: Value = serde_json::from_str(&rep.json).map_err(|_| "无归档依据")?;
                if s.engineering.spec.task != eng::Task::Workbench
                    || data["run"]["run_id"] != run
                    || data["run"]["durable"] != true
                    || fp.trim().is_empty()
                    || !data["findings"].as_array().is_some_and(|list| {
                        list.iter().any(|r| {
                            r["seq"] == seq
                                && r["kind"] == "violation"
                                && r["fingerprint"] == fp
                                && r["run_id"] == run
                        })
                    })
                {
                    return Err("仅可交接已归档违规项".into());
                }
                Op::Handoff(run, seq, fp)
            }
            Command::CancelRun(_) => return Err("仅允许取消本次启动的批次".into()),
            Command::Favorites => Op::Favorites(None),
            Command::AddFavorite(title) => {
                let n = s.exchange.favorite_version.ok_or("先同步个人收藏")?;
                let mut items = s.exchange.favorites.clone();
                if title.trim().is_empty() || title.chars().count() > 100 {
                    return Err("收藏名限 1 到 100 字".into());
                }
                let params =
                    json!({"spec":s.engineering.spec,"camera":self.camera_pose}).to_string();
                if items.iter().any(|v| {
                    v["kind"] == "plant-ui-engineering"
                        && v["name"] == title.trim()
                        && v["params"] == params
                }) {
                    return Err("同一参数和视角已经收藏".into());
                }
                items.push(json!({"kind":"plant-ui-engineering","id":format!("plant-ui-{}-{}",chrono::Utc::now().timestamp_millis(),token()),"name":title.trim(),"params":params}));
                Op::Favorites(Some((
                    n,
                    serde_json::to_string(&items).map_err(|e| e.to_string())?,
                )))
            }
            _ => unreachable!(),
        };
        let n = token();
        let job = Job {
            generation: auth::access_generation(),
            cancel: Arc::new(AtomicBool::new(false)),
            origin: model_update_api::base_url(),
            actor: s.dimensions.actor.clone(),
            scope,
            op,
        };
        self.survey.review_cancel = Some(job.cancel.clone());
        self.bridge
            .req
            .send(data::Req::Survey(Request::Review(n, Box::new(job))))
            .map_err(|_| "校审线程不可用")?;
        s.exchange.pending = Some(n);
        s.exchange.message = "正在核对校审身份与范围…".into();
        Ok(())
    }
}
pub(super) fn settle(s: &mut Session, result: Outcome<ResultData>) {
    let x = &mut s.exchange;
    x.pending = None;
    match result {
        Ok(ResultData::Opened(mut data)) => {
            data.run = x.run.take();
            data.handoff = x.handoff.take();
            data.imported = x.imported.take();

            data.favorites = std::mem::take(&mut x.favorites);
            data.favorite_version = x.favorite_version;
            data.message = if data.can_save {
                "已读取云端，未覆盖本机。确认时保留其他作者尺寸。"
            } else {
                "任务只读，请核对负责人、状态和文档格式。"
            }
            .into();
            *x = *data;
        }
        Ok(ResultData::Saved(receipt)) => {
            x.revision = receipt["recordRevision"].as_str().map(str::to_owned);
            x.version = receipt["dimensionDocumentVersion"].as_u64().unwrap();
            x.remote = Document::parse(receipt["dimensionDocument"].clone()).ok();
            x.linked = x.remote.as_ref().is_some_and(|doc| {
                doc.records
                    .iter()
                    .filter(|r| r.author_id == s.dimensions.actor)
                    .all(|r| {
                        s.dimensions
                            .local
                            .document
                            .records
                            .iter()
                            .any(|d| d.id == r.id)
                    })
            });
            x.message = format!("已核对保存回执，尺寸 v{}。", x.version);
            x.summary = format!("{} · {} · {}", x.task, x.form, x.node);
            x.snapshot = Some(receipt);
        }
        Ok(ResultData::Run(run, status)) => {
            x.run = matches!(
                status.as_str(),
                "queued" | "running" | "cancelling" | "pending"
            )
            .then(|| run.clone());
            x.message = format!("正式批次 {run} · {status}，请按运行号查阅进度");
            s.engineering.change(eng::Spec {
                scope: run,
                ..eng::Spec::new(eng::Task::Workbench)
            });
        }
        Ok(ResultData::Handoff(id)) => {
            x.message = format!("已创建校审工单 {id}，未发起豁免。");
            x.handoff = Some(id);
        }
        Ok(ResultData::Favorites(n, items)) => {
            x.favorite_version = Some(n);
            x.favorites = items;
            x.message = format!("个人收藏已同步，版本 {n}");
        }
        Err(Failure::Conflict) => {
            x.conflict = true;
            x.can_save = false;
            x.favorite_version = None;
            x.message =
                "409 版本冲突，未覆盖。请备份并重读任务或收藏，再选择保留本机或恢复云端。".into()
        }
        Err(Failure::Other(e)) => {
            x.message = e;
            x.can_save = false;
            x.favorite_version = None;
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    #[test]
    fn repeated_import_keeps_distinct_history_and_ignores_exact_copies() {
        let mut s = Session::default();
        let v = json!([{"id":"same","kind":"plant_ui_clearance","origin":{"worldPos":[0,0,0]},"target":{"worldPos":[0.2,0,0]},"plantUI":{"method":"Gap","tool":"Rows","units":"mm","value":100}}]);
        let row = exchange::records(&v).unwrap();
        assert_eq!(add_rows(&mut s, row.clone()), 1);
        assert_eq!(add_rows(&mut s, row.clone()), 0);
        let mut next = row;
        next[0].value = 80.;
        assert_eq!(add_rows(&mut s, next.clone()), 1);
        assert_eq!(add_rows(&mut s, next), 0);
        assert_eq!(
            s.saved.records.iter().map(|r| r.value).collect::<Vec<_>>(),
            [100., 80.]
        );
    }
    #[test]
    fn receipt_requires_every_field_except_equivalent_json_numbers() {
        let body = json!({"recordBaseRevision":"rev-1","dimensionDocumentBaseVersion":2,"dimensionDocument":{"a":[0.0,0.5,1.0]},"measurements":[{"worldPos":[0.0,1.5,0.0]}]});
        let mut reply = json!({"recordRevision":"rev-2","operatorId":"a","currentNode":"sj","dimensionDocumentVersion":3,"dimensionDocument":{"a":[0,0.5,1]},"measurements":[{"worldPos":[0,1.5,0]}]});
        assert!(verify_receipt(&reply, &body, "a", "sj").is_ok());
        reply["measurements"][0]["worldPos"][1] = json!(1.50001);
        assert!(verify_receipt(&reply, &body, "a", "sj").is_err());
        reply["measurements"] = body["measurements"].clone();
        reply["dimensionDocument"]["extension"] = json!({"protected":true});
        assert!(verify_receipt(&reply, &body, "a", "sj").is_err());
    }
    #[test]
    fn identity_and_revision_are_required() {
        let scope = json!(["DEMO", "/ALL", "1516"]);
        let task = json!({"id":"task-7","formId":"f","requesterId":"a","status":"draft","currentNode":"sj"});
        assert!(open(&task, &json!([]), &scope, "a").unwrap().can_save);
        assert!(!open(&task, &json!([]), &scope, "b").unwrap().can_save);
        let mut terminal = task.clone();
        terminal["status"] = "cancelled".into();
        assert!(!open(&terminal, &json!([]), &scope, "a").unwrap().can_save);
        let src = json!({"taskId":"task-7","formId":"f","operatorId":"a","currentNode":"sj","recordRevision":"v","modelContext":{"project":"OTHER"}});
        assert!(open(&task, &json!([src]), &scope, "a").is_err());
        assert!(favorites(&json!({"payload":"[{},{}]","revision":2})).is_err());
        let mut body = json!({"recordBaseRevision":"v","dimensionDocumentBaseVersion":1});
        let mut rec = json!({"recordRevision":"v","operatorId":"a","currentNode":"sj","dimensionDocumentVersion":2});
        assert!(verify_receipt(&rec, &body, "a", "sj").is_err());
        rec["recordRevision"] = "v2".into();
        body["annotations"] = json!([{"id":"one"}]);
        assert!(verify_receipt(&rec, &body, "a", "sj").is_err());
    }
    #[tokio::test]
    #[ignore = "only isolated local DEMO RocksDB with explicitly supplied test login"]
    async fn isolated_review_roundtrip() {
        let env = |k| std::env::var(k).unwrap();
        let origin = env("PLANT_REVIEW_ORIGIN");
        assert!(
            origin
                .strip_prefix("http://127.0.0.1:")
                .is_some_and(|p| p.parse::<u16>().is_ok())
        );
        let task = env("PLANT_REVIEW_TEST_TASK");
        let actor = env("PLANT_REVIEW_TEST_ACTOR");
        assert_eq!(actor, "MEAS001");
        model_update_api::update_base_url(origin.clone());
        let id = Identity {
            project: "DEMO".into(),
            mdb: "/ALL".into(),
            namespace: "1516".into(),
        };
        let scope = exchange::scope(&id.project, &id.mdb, &id.namespace);
        let job = |op| Job {
            op,
            scope: scope.clone(),
            actor: actor.clone(),
            generation: auth::access_generation(),
            cancel: Arc::new(AtomicBool::new(false)),
            origin: origin.clone(),
        };
        let read = job(Op::Load(task.clone()));
        let ResultData::Opened(state) = read.run(&origin, &id).await.unwrap() else {
            panic!()
        };
        assert_eq!(state.form, "FORM-MEAS-01A2BCA8");
        assert!(state.can_save);
        let mut s = Session::default();
        s.exchange = *state;
        s.dimensions.actor = actor.clone();
        s.dimensions.local = dimensions::Local::new("local".into());
        let r = calculate(
            Tool::Distance,
            &Settings::default(),
            &[
                Anchor::default(),
                Anchor {
                    p: [300., 400., 0.],
                    ..Default::default()
                },
            ],
        )
        .unwrap();
        let mut row = r;
        row.id = s.exchange.version + 100;
        s.retain(row.clone());
        s.dimensions
            .command(
                dimensions::Command::Convert(row.id),
                &s.saved.records,
                &s.frame,
            )
            .unwrap();
        s.dimensions
            .command(dimensions::Command::Place, &[], &s.frame)
            .unwrap();
        issue(&mut s, row.id, "净距待核对").unwrap();
        assert!(issue(&mut s, row.id, "重复").is_err());
        let payload = make_payload(&s, &scope).unwrap();
        let post = job(Op::Confirm {
            payload: payload.clone(),
            node: "sj".into(),
        });
        let ResultData::Saved(record) = post.run(&origin, &id).await.unwrap() else {
            panic!()
        };
        assert_eq!(record["annotations"][0]["id"], "NOTE-1");
        assert_eq!(record["measurements"][0]["payload"], "opaque");
        assert_eq!(record["note"], "KEEP");
        assert_eq!(record["dimensionDocumentVersion"], s.exchange.version + 1);
        assert!(matches!(
            post.run(&origin, &id).await,
            Err(Failure::Conflict)
        ));
        let ResultData::Opened(latest) = read.run(&origin, &id).await.unwrap() else {
            panic!()
        };
        assert_ne!(latest.revision, s.exchange.revision);
        let other = env("PLANT_REVIEW_TEST_FOREIGN");
        let mut unauthorized = payload.clone();
        unauthorized["recordBaseRevision"] = record["recordRevision"].clone();
        unauthorized["dimensionDocumentBaseVersion"] = record["dimensionDocumentVersion"].clone();
        let err = read
            .api(&other, "/api/review/records", Some(&unauthorized))
            .await
            .unwrap_err();
        assert!(
            matches!(err,Failure::Other(ref why) if why.contains("权限")),
            "{err:?}"
        );
        let ResultData::Favorites(n, mut items) =
            job(Op::Favorites(None)).run(&origin, &id).await.unwrap()
        else {
            panic!()
        };
        items.push(json!({"id":format!("n-{n}"),"kind":"plant-ui-engineering","name":"TEST","params":"{}"}));
        let f = job(Op::Favorites(Some((
            n,
            serde_json::to_string(&items).unwrap(),
        ))));
        assert!(
            matches!(f.run(&origin,&id).await.unwrap(),ResultData::Favorites(v,l) if v==n+1&&l==items)
        );
        assert!(matches!(f.run(&origin, &id).await, Err(Failure::Conflict)));
        println!(
            "review version={} favorites={} retained annotation and extension, rejected stale/foreign writes",
            latest.version,
            n + 1
        );
    }
}
