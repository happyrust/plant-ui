//! 归属编辑和复核。编辑草稿与预览绑定，提交使用服务端返回的版本。
use crate::{data::Req, model_update_api, spatial_api::Identity};
use plant_ui::RefU64;
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::mpsc::Sender, time::Duration};

/// 旧服务或已关闭人工纠正的模型服务只能查看。
pub(crate) async fn can_edit(base: &str, id: RefU64, identity: &Identity) -> anyhow::Result<()> {
    let mut body = json!({"refnos":[id.to_string()]});
    for (k, v) in [
        ("project", &identity.project),
        ("mdb", &identity.mdb),
        ("namespace", &identity.namespace),
    ] {
        if !v.is_empty() {
            body[k] = json!(v);
        }
    }
    let answer: Value = model_update_api::post(
        base,
        "/api/v1/rooms/assignments/resolve",
        body.to_string(),
        Duration::from_secs(30),
    )
    .await
    .map_err(|_| anyhow::anyhow!("当前服务不支持编辑或暂不可用"))?;
    let row = &answer["rows"][0];
    anyhow::ensure!(
        row["refno"] == id.to_string()
            && answer["revision"].as_str().is_some_and(|v| !v.is_empty()),
        "归属信息不完整，请刷新"
    );
    anyhow::ensure!(
        !matches!(
            row["noun"].as_str(),
            None | Some("SITE" | "WORL" | "WORLD" | "ZONE" | "PIPE" | "BRAN" | "GPSET" | "GPWL")
        ) && answer["rooms"].get(id.to_string().as_str()).is_none(),
        "请选择实际构件"
    );
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Job {
    pub seq: u64,
    op: &'static str,
    body: Value,
    start: usize,
}
pub async fn send(job: Job, identity: Identity) -> anyhow::Result<Value> {
    let base = model_update_api::base_url();
    let mut path = format!("/api/v1/rooms/assignments/{}", job.op);
    let mut body = job.body;
    if job.op == "history" {
        path.push_str(&format!("?start={}&limit=15", job.start));
    }
    for (key, val) in [
        ("project", identity.project),
        ("mdb", identity.mdb),
        ("namespace", identity.namespace),
    ] {
        if !val.is_empty() {
            if job.op == "history" {
                path.push_str(&format!("&{key}={}", model_update_api::urlencode(&val)));
            } else {
                body[key] = json!(val);
            }
        }
    }
    if job.op == "history" {
        return model_update_api::get(&base, &path).await;
    }
    model_update_api::post(&base, &path, body.to_string(), Duration::from_secs(90)).await
}

#[derive(Default)]
pub struct Editor {
    visible: bool,
    seq: u64,
    busy: bool,
    op: &'static str,
    ids: BTreeSet<String>,
    from: String,
    to: String,
    primary: String,
    query: String,
    reason: String,
    action: usize,
    allow_empty: bool,
    undo: Option<String>,
    info: Value,
    preview: Value,
    request: Value,
    history: Option<Value>,
    start: usize,
    filter: String,
    notice: String,
    success: bool,
    selected: BTreeSet<String>,
}
const OPS: [(&str, &str); 6] = [
    ("replace", "替换归属"),
    ("add", "新增归属"),
    ("remove", "移除归属"),
    ("set_primary", "设置主房间"),
    ("reset", "恢复自动计算"),
    ("confirm", "确认保留人工结果"),
];
fn status(v: &Value) -> &'static str {
    match v.as_str() {
        Some("automatic") => "自动计算",
        Some("confirmed") => "人工已确认",
        Some("pending") => "待复核",
        Some("invalid") => "目标失效",
        _ => "未知",
    }
}
fn ids(v: &Value) -> impl Iterator<Item = &str> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str)
}
fn label(rooms: &Value, k: &str) -> String {
    if k.is_empty() {
        return "请选择房间".into();
    }
    let room = &rooms[k];
    format!(
        "{} · {} · {}",
        room["room_num"].as_str().unwrap_or("失效"),
        room["site_name"].as_str().unwrap_or(""),
        k.replace('_', "/")
    )
}
fn group(rooms: &Value, v: &Value) -> String {
    let parts = ids(v).map(|s| label(rooms, s)).collect::<Vec<_>>();
    if parts.is_empty() {
        "无".into()
    } else {
        parts.join("，")
    }
}
fn picker(
    ui: &mut egui::Ui,
    rooms: &Value,
    field: &str,
    value: &mut String,
    query: &str,
    choices: Option<&BTreeSet<String>>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(field);
        egui::ComboBox::from_id_salt(field)
            .width(ui.available_width().clamp(150., 410.))
            .selected_text(label(rooms, value))
            .show_ui(ui, |ui| {
                ui.selectable_value(value, String::new(), "请选择");
                let options: BTreeSet<String> = choices.cloned().unwrap_or_else(|| {
                    rooms
                        .as_object()
                        .into_iter()
                        .flat_map(|o| o.keys().cloned())
                        .collect()
                });
                for k in options {
                    let text = label(rooms, &k);
                    let detail = format!(
                        "{}  {}",
                        text,
                        rooms[&k]["name"].as_str().unwrap_or_default()
                    );
                    if format!("{detail} {k}")
                        .to_lowercase()
                        .contains(&query.trim().to_lowercase())
                    {
                        ui.selectable_value(value, k, text).on_hover_text(detail);
                    }
                }
            });
    });
}
fn batch(seq: u64) -> String {
    #[cfg(target_arch = "wasm32")]
    let t = (js_sys::Date::now() * 1000. + js_sys::Math::random() * 1000.) as u64;
    #[cfg(not(target_arch = "wasm32"))]
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("room_{t}_{seq}")
}
impl Editor {
    pub fn invalidate(&mut self) {
        *self = Self {
            seq: self.seq.wrapping_add(1),
            ..Default::default()
        };
    }
    fn dispatch(&mut self, op: &'static str, body: Value, tx: &Sender<Req>) {
        self.seq = self.seq.wrapping_add(1);
        self.busy = true;
        self.op = op;
        self.notice.clear();
        self.success = false;
        if tx
            .send(Req::Assignment(Job {
                seq: self.seq,
                op,
                body,
                start: self.start,
            }))
            .is_err()
        {
            self.busy = false;
            self.notice = "服务连接已断开，请重新连接".into();
        }
    }
    pub fn open(&mut self, items: Vec<RefU64>, from: Option<RefU64>, tx: &Sender<Req>) {
        if self.busy {
            return;
        }
        self.invalidate();
        self.visible = true;
        self.ids = items.into_iter().map(|v| v.to_string()).collect();
        self.from = from.map(|v| v.to_string()).unwrap_or_default();
        self.dispatch(
            "resolve",
            json!({"refnos":self.ids,"descendants":self.ids.len()==1}),
            tx,
        );
    }
    pub fn history(&mut self, start: usize, tx: &Sender<Req>) {
        if self.busy {
            return;
        }
        let filter = std::mem::take(&mut self.filter);
        self.invalidate();
        self.start = start;
        self.filter = filter;
        self.visible = true;
        self.dispatch("resolve", json!({"all_corrections":true}), tx);
        self.history = Some(Value::Null);
    }
    pub fn receive(&mut self, seq: u64, result: Result<Value, String>) -> bool {
        if seq != self.seq || !self.busy {
            return false;
        }
        self.busy = false;
        match result {
            Err(msg) => {
                self.notice = if msg.contains("404") || msg.contains("route_missing") {
                    "当前服务不支持归属纠正，显示的仅为自动计算结果。".into()
                } else {
                    msg
                };
            }
            Ok(value) => match self.op {
                "resolve" => {
                    self.info = value;
                    if self.history.is_none() && self.from.is_empty() {
                        let current = self.info["rows"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|v| self.ids.contains(v["refno"].as_str().unwrap_or("")))
                            .flat_map(|row| ids(&row["effective"]))
                            .collect::<BTreeSet<_>>();
                        if current.len() == 1 {
                            self.from = current.first().unwrap().to_string();
                        }
                        if current.is_empty() {
                            self.action = 1;
                        }
                    }
                }
                "history" => self.history = Some(value),
                "preview" => {
                    self.request["revision"] = value["revision"].clone();
                    self.preview = value;
                }
                _ => {
                    if value["committed"] == true {
                        self.success = true;
                        self.preview = Value::Null;
                        self.notice = format!(
                            "已保存 · 批次 {}",
                            value["batch"].as_str().unwrap_or_default()
                        );
                        return true;
                    }
                    self.notice = "服务未确认提交，请核对修改记录".into();
                }
            },
        }
        false
    }
    fn stage(&mut self, tx: &Sender<Req>) {
        let action = if self.undo.is_some() {
            "undo"
        } else {
            OPS[self.action].0
        };
        fn optional(v: &str) -> Option<&str> {
            (!v.is_empty()).then_some(v)
        }
        let edit = json!({"action":action,"refnos":self.ids,"undo_batch":self.undo,
            "from":if matches!(action,"replace"|"remove"){optional(&self.from)}else{None},
            "to":if matches!(action,"add"|"replace"|"set_primary"){optional(&self.to)}else{None},
            "primary":if matches!(action,"add"|"replace"|"remove"){optional(&self.primary)}else{None},"allow_empty":self.allow_empty});
        self.request = json!({"edit":edit,"reason":self.reason.trim(),"batch":batch(self.seq)});
        self.dispatch("preview", self.request.clone(), tx);
    }
    fn show_preview(&mut self, ui: &mut egui::Ui, tx: &Sender<Req>) {
        let rooms = &self.preview["rooms"];
        ui.strong(format!(
            "变更预览 · {} 个构件",
            self.preview["changes"].as_array().map_or(0, Vec::len)
        ));
        ui.label(format!(
            "已校验 SITE  {}",
            self.preview["sites"]
                .as_object()
                .into_iter()
                .flat_map(|o| o.iter())
                .map(|(k, v)| format!("{} ({k})", v.as_str().unwrap_or("")))
                .collect::<Vec<_>>()
                .join("、")
        ));
        ui.label(format!("原因  {}", self.reason));
        if let Some(rows) = self.preview["changes"].as_array() {
            egui::ScrollArea::vertical()
                .id_salt("preview")
                .max_height(300.)
                .show(ui, |ui| {
                    for row in rows {
                        let a = &row["after"];
                        ui.label(format!(
                            "{}   {} → {}",
                            a["refno"].as_str().unwrap_or(""),
                            group(rooms, &row["before"]["effective"]),
                            group(rooms, &a["effective"])
                        ));
                        ui.weak(format!(
                            "主房间  {}   {}",
                            a["primary"]
                                .as_str()
                                .map(|s| label(rooms, s))
                                .unwrap_or_else(|| "无".into()),
                            status(&a["status"])
                        ));
                        ui.separator();
                    }
                });
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("返回修改").clicked() {
                self.preview = Value::Null;
                self.notice.clear();
            }
            if ui.button("确认保存整批变更").clicked() {
                let op = match self.request["edit"]["action"].as_str() {
                    Some("reset" | "undo") => "revert",
                    Some("confirm") => "review",
                    _ => "apply",
                };
                self.dispatch(op, self.request.clone(), tx);
            }
        });
    }
    fn form(&mut self, ui: &mut egui::Ui, tx: &Sender<Req>) {
        if let Some(b) = &self.undo {
            ui.heading(format!("撤销整个批次 {b}"));
        } else {
            ui.strong(format!("已选 {} 个构件 · 仅修改自身归属", self.ids.len()));
            let rooms = &self.info["rooms"];
            let mut choices = BTreeSet::new();
            let mut jump = None;
            egui::ScrollArea::vertical()
                .id_salt("targets")
                .max_height(158.)
                .show(ui, |ui| {
                    for row in self.info["rows"].as_array().into_iter().flatten() {
                        let id = row["refno"].as_str().unwrap_or("");
                        if !self.ids.contains(id) {
                            if ui.button(format!("来自成员 {id} · 转到成员纠正")).clicked()
                            {
                                jump = crate::room_catalog::parse(id);
                            }
                            continue;
                        }
                        ui.label(format!(
                            "{id}  {}   {}",
                            row["name"].as_str().unwrap_or_default(),
                            status(&row["status"])
                        ));
                        ui.weak(format!("自动计算  {}", group(rooms, &row["automatic"])));
                        if !row["correction"].is_null() {
                            ui.label(format!(
                                "人工指定  {}",
                                group(rooms, &row["correction"]["rooms"])
                            ));
                        }
                        ui.label(format!(
                            "生效  {}   主房间  {}",
                            group(rooms, &row["effective"]),
                            row["primary"]
                                .as_str()
                                .map(|s| label(rooms, s))
                                .unwrap_or_else(|| "无".into())
                        ));
                        choices.extend(
                            ids(&row["effective"])
                                .chain(ids(&row["correction"]["rooms"]))
                                .map(String::from),
                        );
                        ui.separator();
                    }
                });
            if let Some(id) = jump {
                self.open(vec![id], None, tx);
                return;
            }
            ui.horizontal_wrapped(|ui| {
                for (i, (_, name)) in OPS.iter().enumerate() {
                    if ui.selectable_value(&mut self.action, i, *name).changed() {
                        self.primary.clear();
                        self.allow_empty = false;
                    }
                }
            });
            if self.action < 4 {
                ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("搜索 SITE、房号、名称或参考号")
                        .desired_width(f32::INFINITY),
                );
                if matches!(self.action, 0 | 2) {
                    picker(
                        ui,
                        rooms,
                        "移出房间",
                        &mut self.from,
                        &self.query,
                        Some(&choices),
                    );
                }
                if matches!(self.action, 0 | 1 | 3) {
                    picker(ui, rooms, "目标房间", &mut self.to, &self.query, None);
                }
                if self.action != 3 {
                    picker(
                        ui,
                        rooms,
                        "主房间（多房必选）",
                        &mut self.primary,
                        &self.query,
                        None,
                    );
                }
                if self.action == 2 {
                    ui.checkbox(
                        &mut self.allow_empty,
                        "确认允许移除最后一个房间，相关提资将被拦截",
                    );
                }
            }
            if self.action == 4 {
                ui.label("恢复到最近一次计算结果，人工修改历史仍会保留。");
            }
            if self.action == 5 {
                ui.label("确认保留现有人工归属，并以最新计算结果为复核基准。");
            }
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.reason)
                .hint_text("填写修改或复核原因（必填）")
                .char_limit(500)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !self.reason.trim().is_empty(),
                    egui::Button::new("预览变更并校验权限"),
                )
                .clicked()
            {
                self.stage(tx);
            }
            if ui.button("查看纠正记录").clicked() {
                self.history(0, tx);
            }
        });
    }
    fn records(&mut self, ui: &mut egui::Ui, tx: &Sender<Req>) {
        let Some(data) = &self.history else { return };
        let rooms = &self.info["rooms"];
        ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .hint_text("按 SITE、房号、专业、参考号、操作人或状态筛选本页")
                .desired_width(f32::INFINITY),
        );
        let q = self.filter.trim().to_lowercase();
        let mut go = None;
        let mut undo = None;
        ui.strong("当前人工归属");
        egui::ScrollArea::vertical()
            .id_salt("pending")
            .max_height(170.)
            .show(ui, |ui| {
                for row in self.info["rows"].as_array().into_iter().flatten() {
                    let id = row["refno"].as_str().unwrap_or("");
                    let spec = row["spec"]
                        .as_i64()
                        .map(plant_ui::room_tree::spec_name)
                        .unwrap_or_default();
                    let text = format!(
                        "{}   {id}   {spec}   {}",
                        status(&row["status"]),
                        group(rooms, &row["correction"]["rooms"])
                    );
                    if !text.to_lowercase().contains(&q) {
                        continue;
                    }
                    ui.horizontal_wrapped(|ui| {
                        let mut on = self.selected.contains(id);
                        if ui.checkbox(&mut on, &text).changed() {
                            if on {
                                self.selected.insert(id.to_owned());
                            } else {
                                self.selected.remove(id);
                            }
                        }
                        if ui.button("查看 / 复核").clicked() {
                            go = crate::room_catalog::parse(id).map(|v| vec![v]);
                        }
                    });
                }
            });
        if !self.selected.is_empty()
            && ui
                .button(format!("批量处理已选 {} 个构件", self.selected.len()))
                .clicked()
        {
            go = Some(
                self.selected
                    .iter()
                    .filter_map(|v| crate::room_catalog::parse(v))
                    .collect(),
            );
        }
        ui.separator();
        ui.strong("历史批次");
        egui::ScrollArea::vertical()
            .id_salt("history")
            .max_height(216.)
            .show(ui, |ui| {
                for item in data["rows"].as_array().into_iter().flatten() {
                    let b = item["batch"].as_str().unwrap_or("");
                    let text = format!(
                        "{}   {}   {}   {b}",
                        item["time"].as_str().unwrap_or(""),
                        item["actor"].as_str().unwrap_or(""),
                        item["reason"].as_str().unwrap_or("")
                    );
                    let changes = item["changes"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default();
                    if !text.to_lowercase().contains(&q)
                        && !changes.iter().any(|c| {
                            format!(
                                "{} {} {}",
                                c["before"]["refno"],
                                group(rooms, &c["before"]["effective"]),
                                group(rooms, &c["after"]["effective"])
                            )
                            .to_lowercase()
                            .contains(&q)
                        })
                    {
                        continue;
                    }
                    ui.collapsing(format!("{text}   · {} 件", changes.len()), |ui| {
                        if ui.button("撤销整批").clicked() {
                            undo = Some(b.to_owned());
                        }
                        for c in changes {
                            ui.label(format!(
                                "{}   {} → {}",
                                c["before"]["refno"].as_str().unwrap_or(""),
                                group(rooms, &c["before"]["effective"]),
                                group(rooms, &c["after"]["effective"])
                            ));
                        }
                    });
                }
            });
        let more = data["more"] == true;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.start > 0, egui::Button::new("上一页"))
                .clicked()
            {
                self.history(self.start.saturating_sub(15), tx);
            }
            ui.label(format!("第 {} 页", self.start / 15 + 1));
            if ui.add_enabled(more, egui::Button::new("下一页")).clicked() {
                self.history(self.start + 15, tx);
            }
        });
        if let Some(b) = undo {
            self.history = None;
            self.undo = Some(b);
        }
        if let Some(items) = go {
            self.open(items, None, tx);
        }
    }
    pub fn show(&mut self, ctx: &egui::Context, tx: &Sender<Req>) {
        if !self.visible {
            return;
        }
        if self.history.as_ref().is_some_and(Value::is_null)
            && self.op == "resolve"
            && !self.busy
            && !self.info.is_null()
        {
            self.dispatch("history", Value::Null, tx);
        }
        let mut visible = true;
        let title = if self.history.is_some() {
            "房间归属纠正记录"
        } else {
            "修改所属房间"
        };
        egui::Window::new(title)
            .id(egui::Id::unique("assignment-editor"))
            .open(&mut visible)
            .order(egui::Order::Foreground)
            .default_pos(ctx.content_rect().center() - egui::vec2(322., 288.))
            .default_width((ctx.content_rect().width() - 36.).clamp(280., 644.))
            .default_height((ctx.content_rect().height() - 56.).clamp(260., 594.))
            .max_height((ctx.content_rect().height() - 50.).max(240.))
            .collapsible(false)
            .resizable(true)
            .vscroll(true)
            .show(ctx, |ui| {
                if !self.notice.is_empty() {
                    ui.label(&self.notice);
                }
                if self.busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("正在核对房间归属…");
                    });
                    return;
                }
                if self.success {
                    if ui.button("查看记录").clicked() {
                        self.history(0, tx);
                    }
                    return;
                }
                if self.info.is_null() {
                    if ui.button("重新读取").clicked() {
                        self.dispatch(
                            "resolve",
                            json!({"refnos":self.ids,"all_corrections":self.history.is_some()}),
                            tx,
                        );
                    }
                    return;
                }
                if self.history.is_some() {
                    self.records(ui, tx);
                } else if !self.preview.is_null() {
                    self.show_preview(ui, tx);
                } else {
                    self.form(ui, tx);
                }
            });
        self.visible = visible || self.busy;
    }
}

pub async fn verify_revision(identity: Identity, revision: &str) -> anyhow::Result<()> {
    let reply = send(
        Job {
            seq: 0,
            op: "resolve",
            start: 0,
            body: json!({"revision":revision}),
        },
        identity,
    )
    .await?;
    anyhow::ensure!(reply["revision"] == revision, "归属版本变化");
    Ok(())
}
pub async fn enrich(
    out: &mut plant_ui::room_browser::Contents,
    room: RefU64,
    identity: &Identity,
    revision: &str,
) -> anyhow::Result<()> {
    let keys = out
        .units
        .iter()
        .flat_map(|u| u.members.iter().map(|m| m.id.to_string()))
        .collect::<Vec<_>>();
    out.revision = Some(revision.into());
    for (index, chunk) in keys
        .chunks(2000)
        .chain(keys.is_empty().then_some(&[][..]))
        .enumerate()
    {
        let reply = send(
            Job {
                seq: 0,
                op: "resolve",
                start: 0,
                body: json!({"revision":revision,"refnos":chunk,"all_corrections":index==0}),
            },
            identity.clone(),
        )
        .await?;
        apply_rows(out, &room.to_string(), revision, chunk, index == 0, &reply)?;
    }
    anyhow::ensure!(out.attribution.len() == keys.len(), "未取齐归属明细");
    Ok(())
}
fn apply_rows(
    out: &mut plant_ui::room_browser::Contents,
    room: &str,
    rev: &str,
    chunk: &[String],
    totals: bool,
    reply: &Value,
) -> anyhow::Result<()> {
    use plant_ui::room_browser::Attribution;
    anyhow::ensure!(reply["revision"] == rev, "归属已更新，请重新加载");
    let rooms = &reply["rooms"];
    let expected = chunk.iter().map(String::as_str).collect::<BTreeSet<_>>();
    for row in reply["rows"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("缺少归属清单"))?
    {
        let raw = row["refno"].as_str().unwrap_or_default();
        let before = ids(&row["automatic"]).any(|v| v == room);
        let after = ids(&row["effective"]).any(|v| v == room);
        if totals && !row["correction"].is_null() {
            out.moved_in += usize::from(after && !before);
            out.moved_out += usize::from(before && !after);
            out.pending += usize::from(
                (before || after) && matches!(row["status"].as_str(), Some("pending" | "invalid")),
            );
        }
        if !expected.contains(raw) {
            continue;
        }
        anyhow::ensure!(after, "构件 {raw} 与房间树归属不符");
        let id = crate::room_catalog::parse(raw).ok_or_else(|| anyhow::anyhow!("无效构件编号"))?;
        let a = Attribution {
            automatic: group(rooms, &row["automatic"]),
            manual: if row["correction"].is_null() {
                String::new()
            } else {
                group(rooms, &row["correction"]["rooms"])
            },
            effective: group(rooms, &row["effective"]),
            primary: row["primary"]
                .as_str()
                .map(|k| label(rooms, k))
                .unwrap_or_default(),
            status: status(&row["status"]).into(),
        };
        anyhow::ensure!(
            a.status != "未知" && out.attribution.insert(id, a).is_none(),
            "重复或未知归属"
        );
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_removed_and_pending_members_and_rejects_mixed_versions() {
        let reply = json!({"revision":"r","rooms":{"a":{"room_num":"R1"},"b":{"room_num":"R2"}},"rows":[
            {"refno":"23001_1","automatic":["a"],"effective":["b"],"primary":"b","status":"pending","correction":{"rooms":["b"]}},
            {"refno":"23001_2","automatic":["b"],"effective":["a"],"primary":"a","status":"confirmed","correction":{"rooms":["a"]}}
        ]});
        let mut data = Default::default();
        assert!(apply_rows(&mut data, "b", "old", &[], true, &reply).is_err());
        apply_rows(&mut data, "b", "r", &["23001_1".into()], true, &reply).unwrap();
        assert_eq!((data.moved_in, data.moved_out, data.pending), (1, 1, 1));
        let m = data.attribution.values().next().unwrap();
        assert!(
            m.pending() && m.manual() && m.automatic.contains("R1") && m.effective.contains("R2")
        );
    }
    #[test]
    fn stale_responses_and_duplicate_commits_cannot_refresh_another_project() {
        let mut editor = Editor {
            busy: true,
            op: "apply",
            seq: 9,
            ..Default::default()
        };
        assert!(!editor.receive(8, Ok(json!({"committed":true}))));
        assert!(editor.receive(9, Ok(json!({"committed":true}))));
        assert!(!editor.receive(9, Ok(json!({"committed":true}))));
    }
}

/// 授权状态只在当前选中项、账号、服务与短时有效期内可复用。
#[derive(Default)]
pub(crate) struct Access {
    epoch: u64,
    key: Option<(Option<RefU64>, u64, String, String)>,
    started: Option<web_time::Instant>,
}
impl Access {
    fn identity(selection: Option<RefU64>) -> (Option<RefU64>, u64, String, String) {
        (
            selection,
            crate::data_publish_api::access_generation(),
            model_update_api::base_url(),
            crate::data_publish_api::base_url(),
        )
    }
    pub fn clear(&mut self, access: &mut plant_ui::vm::RoomEditAccess) {
        self.epoch = self.epoch.wrapping_add(1);
        self.started = None;
        access.checks.clear();
    }
    pub fn sync(&mut self, access: &mut plant_ui::vm::RoomEditAccess, selection: Option<RefU64>) {
        let key = Self::identity(selection);
        if self.key.as_ref() != Some(&key)
            || self
                .started
                .is_some_and(|v| v.elapsed() >= Duration::from_secs(30))
        {
            self.clear(access);
            self.key = Some(key);
        }
    }
    pub fn request(
        &mut self,
        access: &mut plant_ui::vm::RoomEditAccess,
        ids: Vec<RefU64>,
        tx: &Sender<Req>,
    ) {
        if ids.is_empty() || access.checks.contains_key(&ids) {
            return;
        }
        self.started.get_or_insert_with(web_time::Instant::now);
        access.checks.insert(ids.clone(), None);
        if tx
            .send(Req::RoomEditAccess(self.epoch, ids.clone()))
            .is_err()
        {
            access.checks.insert(ids, Some(Err("连接已断开".into())));
        }
    }
    pub fn receive(
        &self,
        access: &mut plant_ui::vm::RoomEditAccess,
        epoch: u64,
        ids: Vec<RefU64>,
        result: Result<(), String>,
    ) {
        if epoch == self.epoch && matches!(access.checks.get(&ids), Some(None)) {
            access.checks.insert(ids, Some(result));
        }
    }
    pub fn valid(
        &self,
        access: &plant_ui::vm::RoomEditAccess,
        ids: &[RefU64],
        selected: Option<RefU64>,
    ) -> bool {
        !ids.is_empty()
            && selected.is_some()
            && self.key.as_ref() == Some(&Self::identity(selected))
            && self
                .started
                .is_some_and(|s| s.elapsed() < Duration::from_secs(30))
            && access.allows(ids)
    }
}
#[cfg(test)]
mod access_tests {
    use super::*;
    #[test]
    fn permission_expires_and_stale_replies_cannot_enable_another_selection() {
        let mut gate = Access::default();
        let mut access = plant_ui::vm::RoomEditAccess::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let k = vec![RefU64(8), RefU64(40)];
        gate.sync(&mut access, Some(k[0]));
        gate.request(&mut access, k.clone(), &tx);
        gate.request(&mut access, k.clone(), &tx);
        assert_eq!(rx.try_iter().count(), 1);
        let old = gate.epoch;
        assert!(!gate.valid(&access, &k, Some(k[0])));
        gate.receive(&mut access, old, k.clone(), Ok(()));
        assert!(gate.valid(&access, &k, Some(k[0])));
        gate.sync(&mut access, Some(RefU64(99)));
        gate.receive(&mut access, old, k.clone(), Ok(()));
        assert!(access.checks.is_empty());
        gate.request(&mut access, k.clone(), &tx);
        gate.receive(&mut access, gate.epoch, k.clone(), Err("无权".into()));
        assert!(!access.allows(&k));
        gate.started = Some(web_time::Instant::now() - Duration::from_secs(31));
        gate.sync(&mut access, Some(RefU64(99)));
        assert!(access.checks.is_empty());
    }
}
