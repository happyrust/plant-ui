//! 增量记录里的只读净变化。筛选、配对、交付单元归属和分页均由模型服务计算。
use std::{
    collections::BTreeSet,
    str::FromStr,
    sync::atomic::{AtomicUsize, Ordering},
};

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime};
use egui::{ComboBox, ScrollArea, TextEdit, Ui};
use crate::style::{tokens::Status, widgets};
use serde::Deserialize;

use crate::{
    Cmd, RefU64,
    model_update::BatchStatus,
    style::tokens::{Density, Tokens},
    task_queue::{KIND_DATA_BATCH, TaskEntry, Vm},
};

pub const PAGE_SIZE: usize = 100;
static NEXT: AtomicUsize = AtomicUsize::new(1);

#[derive(Debug, Clone, PartialEq)]
pub enum Window {
    Time {
        since: Option<String>,
        until: Option<String>,
    },
    Batch(u32, u32),
    Pinned(u32, u32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    pub id: u64,
    pub project: String,
    pub mdb: String,
    pub namespace: String,
    pub dbnum: u32,
    pub site: String,
    pub window: Window,
    pub by_name: bool,
    pub by_unit: bool,
    pub ignore_coordinate_roundoff: bool,
    pub cursor: usize,
}

impl Query {
    pub fn matches(&self, report: &Report) -> bool {
        self.dbnum == report.dbnum
            && self.by_name == report.by_name
            && self.by_unit == report.by_unit
            && self.ignore_coordinate_roundoff == report.roundoff_applied()
            && match self.window {
                Window::Pinned(a, b) => report.a == Some(a) && report.b == Some(b),
                Window::Batch(from, b) => {
                    report.b == Some(b) && report.a.is_some_and(|a| a > 0 && a < from)
                }
                Window::Time { .. } => true,
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Site {
    name: String,
    refno: String,
    previous_name: Option<String>,
    paired_refno: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Row {
    category: String,
    name: String,
    noun: String,
    old_refno: Option<String>,
    new_refno: Option<String>,
    reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Report {
    dbnum: u32,
    by_name: bool,
    by_unit: bool,
    a: Option<u32>,
    b: Option<u32>,
    first_save: Option<String>,
    last_save: Option<String>,
    sites: Vec<Site>,
    total: usize,
    added: usize,
    deleted: usize,
    modified: usize,
    hidden_renumbered: usize,
    hidden_coordinate_roundoff: Option<usize>,
    unassigned: usize,
    warnings: Vec<String>,
    items: Vec<Row>,
    next_cursor: Option<usize>,
}

impl Report {
    pub fn roundoff_applied(&self) -> bool {
        self.hidden_coordinate_roundoff.is_some()
    }
}

#[derive(Default, Debug, Clone)]
pub struct Response {
    id: u64,
    result: Option<Result<Report, String>>,
}

impl Response {
    pub fn start(&mut self, id: u64) {
        *self = Self { id, result: None };
    }

    pub fn complete(&mut self, id: u64, result: Result<Report, String>) {
        if id == self.id && self.result.is_none() {
            self.result = Some(result);
        }
    }
}

/// 不改全局队列监视开关。页面可见且按名称跟随时，水位没变就复用前次批次。
#[derive(Debug, Clone, PartialEq)]
pub struct WindowCheck {
    pub id: u64,
    pub dbnum: u32,
    project: String,
    pub known: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct WindowUpdate {
    dbnum: u32,
    project: String,
    applied: Option<u32>,
    entries: Option<Vec<TaskEntry>>,
}

impl WindowCheck {
    pub fn update(&self, applied: u32, tasks: Option<Vec<TaskEntry>>) -> WindowUpdate {
        let mut pending = false;
        let entries = tasks.map(|mut list| {
            list.retain_mut(|e| {
                if e.kind != KIND_DATA_BATCH
                    || e.dbnum != Some(self.dbnum)
                    || (!self.project.is_empty()
                        && !e.project.is_empty()
                        && e.project != self.project)
                {
                    return false;
                }
                if matches!(e.state.as_str(), "queued" | "running") {
                    pending = true;
                }
                if applied_bounds(e, self.dbnum).is_none() {
                    return false;
                }
                if let Some(result) = &mut e.result {
                    result.units = Vec::new();
                }
                true
            });
            list
        });
        WindowUpdate {
            dbnum: self.dbnum,
            project: self.project.clone(),
            // 水位可能先于任务回执到达。下一次仍要查到这次入库的终态。
            applied: (!pending).then_some(applied),
            entries,
        }
    }
}

#[derive(Default, Debug, Clone)]
pub struct WindowList {
    id: u64,
    pending: bool,
    snapshot: Option<WindowUpdate>,
    error: Option<String>,
}

impl WindowList {
    pub fn start(&mut self, id: u64) {
        self.id = id;
        self.pending = true;
        self.error = None;
    }

    pub fn complete(&mut self, id: u64, result: Result<WindowUpdate, String>) {
        if self.id != id || !self.pending {
            return;
        }
        self.pending = false;
        match result {
            Ok(mut next) => {
                if next.entries.is_none() {
                    next.entries = self
                        .snapshot
                        .take()
                        .filter(|s| s.dbnum == next.dbnum && s.project == next.project)
                        .and_then(|s| s.entries);
                }
                self.snapshot = Some(next);
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn current(&self, dbnum: u32, project: &str) -> Option<&WindowUpdate> {
        self.snapshot
            .as_ref()
            .filter(|s| s.dbnum == dbnum && s.project == project)
    }
}

fn parse_time(value: &str) -> Result<Option<DateTime<Local>>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if let Ok(time) = DateTime::parse_from_rfc3339(value) {
        return Ok(Some(time.with_timezone(&Local)));
    }
    let local = ["%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S"]
        .iter()
        .find_map(|fmt| NaiveDateTime::parse_from_str(value, fmt).ok())
        .or_else(|| {
            NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
        })
        .and_then(|time| time.and_local_timezone(Local).single());
    local
        .map(Some)
        .ok_or_else(|| format!("无法确定本地时间“{value}”，请输入 年-月-日 时:分 或带时区的时间"))
}

/// 数据已应用时模型仍可能没有追平。用同库、同窗口的入库回执判定，保留任务原状态。
fn applied_bounds(entry: &TaskEntry, dbnum: u32) -> Option<(u32, u32)> {
    if entry.kind != KIND_DATA_BATCH
        || entry.dbnum != Some(dbnum)
        || !matches!(entry.state.as_str(), "succeeded" | "partial")
    {
        return None;
    }
    let (from, to) = (entry.start_sesno?, entry.end_sesno?);
    let outcome = entry.result.as_ref()?;
    let batch = outcome.batch.as_ref()?;
    if from <= 1
        || from > to
        || outcome.is_absorbed()
        || batch.status != BatchStatus::Applied
        || (batch.dbnum, batch.start_sesno, batch.end_sesno) != (dbnum, from, to)
    {
        return None;
    }
    Some((from as u32, to as u32))
}

fn applied_window(entry: &TaskEntry, dbnum: u32) -> Option<(u32, u32, String)> {
    let (from, to) = applied_bounds(entry, dbnum)?;
    let batch = entry.result.as_ref()?.batch.as_ref()?;
    let start = local_stamp(
        entry
            .start_sesno_time
            .as_deref()
            .or(batch.start_sesno_time.as_deref()),
    );
    let end = local_stamp(
        entry
            .end_sesno_time
            .as_deref()
            .or(batch.end_sesno_time.as_deref()),
    );
    let mut label = if from == to {
        end
    } else {
        format!("{start} – {end}")
    };
    if entry.state == "partial" {
        label.push_str(" · 数据已入库，任务部分完成");
    }
    Some((from, to, label))
}

fn local_stamp(value: Option<&str>) -> String {
    value
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| {
            t.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "保存时间未知".into())
}

#[derive(Default, Debug)]
pub(crate) struct State {
    initialized: bool,
    editing: bool,
    warnings_open: bool,
    db: String,
    site: String,
    since: String,
    until: String,
    batch: Option<(u32, u32)>,
    explicit_window: bool,
    waiting_for_window: Option<WindowCheck>,
    previous_check: u64,
    next_window_check: f64,
    by_name: bool,
    units_by_ref: bool,
    ignore_roundoff: bool,
    request: Option<Query>,
    // 同一帧里 egui 可能再次布局，此时宿主尚未收到 LoadIncrementView。
    previous_response: Option<u64>,
    error: Option<String>,
}

impl State {
    fn show_units(&self) -> bool {
        self.by_name || self.units_by_ref
    }

    fn follows_latest(&self) -> bool {
        self.by_name
            && !self.explicit_window
            && self.since.trim().is_empty()
            && self.until.trim().is_empty()
    }

    // 按名称时跟随本库最近入库的增量，手选保存窗口和时间范围优先。
    fn follow_applied_batch(&mut self, entries: &[&TaskEntry]) -> bool {
        if !self.follows_latest() {
            return false;
        }
        let Ok(dbnum) = self.db.trim().parse::<u32>() else {
            return false;
        };
        let latest = entries
            .iter()
            .filter_map(|e| applied_bounds(e, dbnum))
            .max_by_key(|&(_, to)| to);
        let Some((from, to)) = latest else {
            return false;
        };
        if self.batch.is_some_and(|(_, end)| to <= end) {
            return false;
        }
        self.batch = Some((from, to));
        true
    }

    fn check_window(&mut self, vm: &Vm, now: f64, initial: bool, cmds: &mut Vec<Cmd>) -> bool {
        let Ok(dbnum) = self.db.trim().parse::<u32>() else {
            return false;
        };
        if dbnum == 0 || !vm.monitoring_off || !self.follows_latest() {
            return false;
        }
        let windows = &vm.increment_windows;
        if !initial
            && (self.editing
                || self.request.is_none()
                || windows.pending
                || now < self.next_window_check)
        {
            return false;
        }
        let check = WindowCheck {
            id: NEXT.fetch_add(1, Ordering::Relaxed) as u64,
            dbnum,
            project: vm.project.clone(),
            known: windows.current(dbnum, &vm.project).and_then(|s| s.applied),
        };
        self.next_window_check = now + 10.0;
        if initial {
            self.previous_check = windows.id;
            self.waiting_for_window = Some(check.clone());
            self.request = None;
            self.error = None;
            self.editing = false;
        }
        cmds.push(Cmd::LoadIncrementWindows(check));
        true
    }

    fn query(&self, vm: &Vm, pin: Option<(u32, u32)>, cursor: usize) -> Result<Query, String> {
        let dbnum = self
            .db
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|db| *db > 0)
            .ok_or("请选择或输入有效的 DB 号")?;
        let window = if let Some((a, b)) = pin {
            Window::Pinned(a, b)
        } else if let Some((from, b)) = self.batch {
            Window::Batch(from, b)
        } else {
            let since = parse_time(&self.since)?;
            let until = parse_time(&self.until)?;
            if matches!((&since,&until), (Some(l), Some(r)) if l >= r) {
                return Err("开始时间必须早于结束时间".into());
            }
            Window::Time {
                since: since.map(|t| t.to_rfc3339()),
                until: until.map(|t| t.to_rfc3339()),
            }
        };
        Ok(Query {
            id: NEXT.fetch_add(1, Ordering::Relaxed) as u64,
            dbnum,
            site: self.site.trim().to_owned(),
            project: vm.project.clone(),
            mdb: vm.mdb.clone(),
            namespace: vm.namespace.clone(),
            window,
            by_name: self.by_name,
            by_unit: self.show_units(),
            ignore_coordinate_roundoff: self.by_name && self.ignore_roundoff,
            cursor,
        })
    }

    fn submit(&mut self, vm: &Vm, pin: Option<(u32, u32)>, cursor: usize, cmds: &mut Vec<Cmd>) {
        self.error = None;
        self.request = None;
        self.editing = false;
        self.warnings_open = false;
        match self.query(vm, pin, cursor) {
            Ok(q) => {
                cmds.push(Cmd::LoadIncrementView(q.clone()));
                self.previous_response = Some(vm.increment.id);
                self.request = Some(q);
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn response<'a>(&mut self, vm: &'a Vm) -> Option<&'a Result<Report, String>> {
        let q = self.request.as_ref()?;
        let current = vm.increment.id;
        if q.project != vm.project
            || q.namespace != vm.namespace
            || q.mdb != vm.mdb
            || (q.id != current && self.previous_response != Some(current))
        {
            *self = Self::default();
            return None;
        }
        if q.id != current {
            return None;
        }
        self.previous_response = None;
        vm.increment.result.as_ref()
    }

    fn pin(&self, report: Option<&Report>) -> Option<(u32, u32)> {
        report
            .and_then(|r| r.a.zip(r.b))
            .or_else(|| match self.request.as_ref()?.window {
                Window::Pinned(a, b) => Some((a, b)),
                _ => None,
            })
    }

    fn db_options(vm: &Vm, entries: &[&TaskEntry]) -> BTreeSet<u32> {
        let mut dbs: BTreeSet<_> = entries.iter().filter_map(|e| e.dbnum).collect();
        dbs.extend(vm.design_dbnums.iter().copied());
        dbs.extend(vm.dbnums.iter().filter_map(|db| {
            (!db.excluded
                && !db.not_in_project
                && matches!(
                    db.db_type.trim().to_ascii_uppercase().as_str(),
                    "" | "DESI" | "ISOD"
                ))
            .then_some(db.dbnum)
        }));
        dbs.remove(&0);
        dbs
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        d: Density,
        vm: &Vm,
        entries: &[&TaskEntry],
        selected: Option<u32>,
        cmds: &mut Vec<Cmd>,
    ) {
        let result = self.response(vm);
        let windows = &vm.increment_windows;
        let manual_entries;
        let entries = if vm.monitoring_off {
            manual_entries = self
                .db
                .trim()
                .parse()
                .ok()
                .and_then(|db| windows.current(db, &vm.project))
                .and_then(|s| s.entries.as_ref())
                .map(|rows| rows.iter().collect::<Vec<_>>())
                .unwrap_or_default();
            manual_entries.as_slice()
        } else {
            entries
        };
        let report = result.and_then(|r| r.as_ref().ok());
        let pin = self.pin(report);
        let mut edited = false;
        let mut submit = false;
        let mut toggle = false;
        let mut roundoff_changed = false;
        ui.spacing_mut().item_spacing.y = d.px(6.0);
        ui.add_space(d.px(6.0));
        // 默认停靠区约 235 点高，查到结果后让出空间。换页和切换口径不展开表单。
        let collapsed =
            !self.editing && (report.is_some() || (self.request.is_some() && result.is_none()));
        if !collapsed {
            let dbs = Self::db_options(vm, entries);
            if !self.initialized
                && let Some(db) = selected
                    .or_else(|| entries.iter().find_map(|e| e.dbnum))
                    .or_else(|| dbs.first().copied())
            {
                self.initialized = true;
                self.db = db.to_string();
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("DB 号");
                let before = self.db.clone();
                widgets::text_input(
                    ui,
                    t,
                    d,
                    ui.scope_id().with("increment-db"),
                    &mut self.db,
                    "DB",
                    d.px(86.),
                );
                ComboBox::from_id_salt("view-dbs")
                    .selected_text("选择库")
                    .show_ui(ui, |ui| {
                        for db in dbs {
                            ui.selectable_value(&mut self.db, db.to_string(), db.to_string());
                        }
                    });
                if self.db != before {
                    self.initialized = true;
                    edited = true;
                    self.site.clear();
                    self.batch = None;
                    self.explicit_window = false;
                }
                ui.label("SITE 节点");
                edited |= ui
                    .add(
                        TextEdit::singleline(&mut self.site)
                            .hint_text("全部 · 名称或参考号")
                            .desired_width(d.px(165.0)),
                    )
                    .changed();
                if let Some(r) =
                    report.filter(|r| Some(r.dbnum) == self.db.parse().ok() && !r.sites.is_empty())
                {
                    ComboBox::from_id_salt("view-sites")
                        .height(d.px(320.0))
                        .selected_text("选择 SITE")
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_value(&mut self.site, String::new(), "全部 SITE")
                                .changed()
                            {
                                edited = true;
                                submit = true;
                            }
                            for site in &r.sites {
                                if let Some(old) = &site.paired_refno
                                    && ui
                                        .selectable_value(
                                            &mut self.site,
                                            site.name.clone(),
                                            format!(
                                                "{}  同名两端 {old} → {}",
                                                site.name, site.refno
                                            ),
                                        )
                                        .changed()
                                {
                                    edited = true;
                                    submit = true;
                                }
                                let label = match &site.previous_name {
                                    Some(old) if !old.is_empty() => {
                                        format!("{old} → {}  {}", site.name, site.refno)
                                    }
                                    _ => format!("{}  {}", site.name, site.refno),
                                };
                                if ui
                                    .selectable_value(&mut self.site, site.refno.clone(), label)
                                    .changed()
                                {
                                    edited = true;
                                    submit = true;
                                }
                            }
                        });
                }
                let mut picked = false;
                let mut auto = false;
                let following = self.follows_latest();
                let label = self.batch.map_or_else(
                    || {
                        if self.since.is_empty() && self.until.is_empty() {
                            "最近一次保存"
                        } else {
                            "自选时间"
                        }
                        .to_owned()
                    },
                    |(from, to)| format!("批次 {from} – {to}"),
                );
                ComboBox::from_id_salt("view-batches")
                    .selected_text(if following {
                        format!("自动 · {label}")
                    } else {
                        label
                    })
                    .show_ui(ui, |ui| {
                        if self.by_name
                            && ui
                                .selectable_label(following, "跟随最近已入库批次")
                                .clicked()
                        {
                            auto = true;
                            picked = true;
                            self.batch = None;
                        }
                        if ui
                            .selectable_label(
                                !following
                                    && self.batch.is_none()
                                    && self.since.is_empty()
                                    && self.until.is_empty(),
                                "最近一次保存",
                            )
                            .clicked()
                        {
                            self.batch = None;
                            picked = true;
                        }
                        if let Ok(dbnum) = self.db.trim().parse::<u32>() {
                            for e in entries {
                                if let Some((from, to, label)) = applied_window(e, dbnum) {
                                    ui.push_id(&e.task_id, |ui| {
                                        let batch = Some((from, to));
                                        if ui
                                            .selectable_label(
                                                !following && self.batch == batch,
                                                format!("批次 {from} – {to} · {label}"),
                                            )
                                            .clicked()
                                        {
                                            self.batch = batch;
                                            picked = true;
                                        }
                                    });
                                }
                            }
                        }
                    });
                if picked {
                    self.explicit_window = !auto;
                    self.since.clear();
                    self.until.clear();
                    edited = true;
                    submit = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (label, stamp) in [
                    ("开始时间（含）", &mut self.since),
                    ("结束时间（不含）", &mut self.until),
                ] {
                    ui.label(label);
                    if ui
                        .add(
                            TextEdit::singleline(stamp)
                                .hint_text("年-月-日 时:分")
                                .desired_width(d.px(155.0)),
                        )
                        .changed()
                    {
                        self.batch = None;
                        self.explicit_window = false;
                        edited = true;
                    }
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if collapsed && ui.add(widgets::button(t, d, "修改筛选")).clicked() {
                self.editing = true;
            }
            toggle |= ui.checkbox(&mut self.by_name, "按名称").changed();
            let mut by_unit = self.show_units();
            if ui
                .add_enabled(
                    !self.by_name,
                    egui::Checkbox::new(&mut by_unit, "按最小交付单元查看"),
                )
                .on_disabled_hover_text("按名称时只显示发生变化的最小交付单元")
                .changed()
            {
                self.units_by_ref = by_unit;
                toggle = true;
            }
            if self.by_name {
                roundoff_changed = ui
                    .checkbox(&mut self.ignore_roundoff, "忽略坐标尾差")
                    .on_hover_text("仅隐藏全部变化都在坐标浮点末位的记录，保留尺寸和方向变化")
                    .changed();
            } else {
                self.ignore_roundoff = false;
            }
            let busy = self.waiting_for_window.is_some()
                || self.request.is_some() && result.is_none() && !self.editing;
            submit |= ui
                .add_enabled(!busy, widgets::button(t, d, "查询").primary().loading(busy))
                .on_disabled_hover_text("正在查询")
                .clicked();
            if collapsed && let Some(r) = report.filter(|r| r.a.is_some()) {
                let first = local_stamp(r.first_save.as_deref());
                let last = local_stamp(r.last_save.as_deref());
                // 小停靠区只留一行，悬停可核对精确到秒的首尾保存。
                let range = if first == last {
                    first.clone()
                } else {
                    format!(
                        "{} – {}",
                        first.get(..16).unwrap_or(&first),
                        last.get(..16).unwrap_or(&last)
                    )
                };
                ui.add(
                    egui::Label::new(egui::RichText::new(range).small().color(t.text_secondary))
                        .truncate(),
                )
                .on_hover_text(format!("实际保存时间 {first} – {last}"));
            }
        });
        if !collapsed {
            ui.colored_label(
                t.text_secondary,
                "按名称只显示变化的最小交付单元，隐藏纯换号。未指定范围时优先看最近已入库批次。",
            );
        }
        // 单独切换尾差时先复查同一会话对。后续仍按原有节奏跟随新的入库批次。
        if roundoff_changed && !edited && !submit && !toggle && pin.is_some() {
            self.waiting_for_window = None;
            self.submit(vm, pin, 0, cmds);
            return;
        }
        toggle |= roundoff_changed;
        let now = ui.input(|i| i.time);
        if submit || toggle || edited {
            self.waiting_for_window = None;
            if (submit || toggle) && self.check_window(vm, now, true, cmds) {
                return;
            }
        } else if let Some(check) = &self.waiting_for_window {
            if check.project != vm.project
                || (check.id != windows.id && self.previous_check != windows.id)
                || !vm.monitoring_off
            {
                self.waiting_for_window = None;
                self.error = Some("服务或监视设置已切换，请重新查询".into());
            } else if check.id != windows.id || windows.pending {
                ui.spinner();
                ui.label("正在读取已入库批次…");
                return;
            } else {
                self.waiting_for_window = None;
                if let Some(error) = &windows.error {
                    self.error = Some(error.clone());
                } else {
                    submit = true;
                }
            }
        }
        if (submit || toggle || (!edited && !self.editing && self.request.is_some()))
            && self.follow_applied_batch(entries)
        {
            // 新批次另解会话，不能复用上一次保存或上一批的翻页游标。
            edited = true;
            submit = true;
        }
        if edited {
            self.request = None;
            self.error = None;
        }
        if submit || toggle {
            self.submit(vm, if toggle && !edited { pin } else { None }, 0, cmds);
            return;
        }
        if let Some(e) = &self.error {
            widgets::notice(ui, t, d, Status::Error, "请检查筛选条件", e);
            return;
        }
        let Some(q) = &self.request else {
            return;
        };
        let cursor = q.cursor;
        if vm.monitoring_off && self.follows_latest() && !self.editing && report.is_some() {
            self.check_window(vm, now, false, cmds);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(
                    (self.next_window_check - now).clamp(1.0, 10.0),
                ));
            if let Some(error) = &windows.error {
                widgets::notice(
                    ui,
                    t,
                    d,
                    Status::Warn,
                    "检查新批次失败，保留上次结果",
                    error,
                );
            }
        }
        match result {
            None => {
                ui.spinner();
                ui.label("正在读取历史保存并比较…");
            }
            Some(Err(e)) => {
                widgets::notice(ui, t, d, Status::Error, "增量查询失败", e);
                if ui.add(widgets::button(t, d, "重试")).clicked() {
                    self.submit(vm, pin, cursor, cmds);
                }
            }
            Some(Ok(r)) => {
                let page = draw_report(
                    ui,
                    t,
                    r,
                    self.site.trim(),
                    cursor,
                    &mut self.warnings_open,
                    cmds,
                );
                if let Some(cursor) = page {
                    self.submit(vm, pin, cursor, cmds);
                }
            }
        }
    }
}

fn draw_report(
    ui: &mut Ui,
    t: &Tokens,
    r: &Report,
    site: &str,
    cursor: usize,
    warnings_open: &mut bool,
    cmds: &mut Vec<Cmd>,
) -> Option<usize> {
    let mut page = None;
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!(
            "DB {} · {} 个{}",
            r.dbnum,
            r.total,
            if r.by_unit { "交付单元" } else { "构件" }
        ));
        ui.colored_label(t.success, format!("新增 {}", r.added));
        ui.colored_label(t.accent, format!("修改 {}", r.modified));
        ui.colored_label(t.danger, format!("删除 {}", r.deleted));
        if r.hidden_renumbered > 0 {
            ui.label(format!("已隐藏纯换号 {} 条", r.hidden_renumbered));
        }
        if let Some(n) = r.hidden_coordinate_roundoff {
            ui.label(format!("已隐藏坐标尾差 {n} 条"));
        }
        if r.unassigned > 0 {
            ui.label(format!("未归属单元 {} 条", r.unassigned));
        }
        if !r.warnings.is_empty()
            && ui
                .selectable_label(
                    *warnings_open,
                    egui::RichText::new(format!("{} 条提示", r.warnings.len())).color(t.warn),
                )
                .on_hover_text(r.warnings.join("\n"))
                .clicked()
        {
            *warnings_open = !*warnings_open;
        }
    });
    ui.horizontal_wrapped(|ui| {
        if r.total > PAGE_SIZE {
            if ui
                .add_enabled(cursor > 0, egui::Button::new("上一页"))
                .clicked()
            {
                page = Some(cursor.saturating_sub(PAGE_SIZE));
            }
            ui.label(format!(
                "{} – {} / {}",
                cursor + 1,
                cursor + r.items.len(),
                r.total
            ));
            if ui
                .add_enabled(r.next_cursor.is_some(), egui::Button::new("下一页"))
                .clicked()
            {
                page = r.next_cursor;
            }
        }
        if let Some((a, b)) = r.a.zip(r.b) {
            let scope = if site.is_empty() { "全部 SITE" } else { site };
            ui.add(egui::Label::new(format!("{scope} · 会话 {a} → {b}")).truncate())
                .on_hover_text(format!(
                    "{scope} · 保存时间 {} – {}",
                    local_stamp(r.first_save.as_deref()),
                    local_stamp(r.last_save.as_deref())
                ));
        }
    });
    ScrollArea::vertical()
        .id_salt((
            "increment-view",
            r.dbnum,
            r.a,
            r.b,
            site,
            r.by_name,
            r.by_unit,
            r.roundoff_applied(),
            cursor,
        ))
        .show(ui, |ui| {
            if *warnings_open {
                for warning in &r.warnings {
                    ui.colored_label(t.warn, warning);
                }
            }
            if r.total == 0 {
                ui.label(if r.a.is_none() {
                    "所选范围没有可比较的保存记录"
                } else if r.hidden_coordinate_roundoff.is_some_and(|n| n > 0) {
                    "仅有坐标尾差，取消勾选可查看"
                } else {
                    "当前条件下没有净变化"
                });
            }
            for row in &r.items {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    let (label, color) = match row.category.as_str() {
                        "added" => ("新增", t.success),
                        "deleted" => ("删除", t.danger),
                        "modified" => ("修改", t.accent),
                        _ => ("未知", t.text_secondary),
                    };
                    ui.colored_label(color, label);
                    ui.strong(if row.name.is_empty() {
                        "未命名"
                    } else {
                        &row.name
                    });
                    ui.label(&row.noun);
                    if let Some(old) = &row.old_refno
                        && row.old_refno != row.new_refno
                    {
                        ui.label(old);
                        if row.new_refno.is_some() {
                            ui.label("→");
                        }
                    }
                    if let Some(new) = &row.new_refno {
                        if let Ok(key) = RefU64::from_str(new)
                            && key.is_valid()
                        {
                            if ui.link(new).on_hover_text("在三维视图中定位").clicked() {
                                cmds.push(Cmd::LocateElement(key));
                            }
                        } else {
                            ui.label(new);
                        }
                    }
                    let reasons = if row.reasons.is_empty() {
                        match row.category.as_str() {
                            "added" => "目标会话新增",
                            "deleted" => "目标会话已删除",
                            _ => "未提供变化明细",
                        }
                        .to_owned()
                    } else {
                        row.reasons.join(" · ")
                    };
                    ui.colored_label(t.text_secondary, reasons);
                });
            }
        });
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    impl State {
        pub(crate) fn test_loaded_page(&mut self, vm: &mut Vm) {
            self.by_name = true;
            self.explicit_window = true;
            self.site = "/SITE-A".into();
            self.submit(vm, Some((4, 1214)), 0, &mut vec![]);
            let query = self.request.as_ref().unwrap();
            assert_eq!(query.dbnum, 8000);
            assert!(query.by_name && query.by_unit);
            vm.increment.start(query.id);
            let report = Report {
                dbnum: query.dbnum,
                by_name: true,
                by_unit: true,
                a: Some(4),
                b: Some(1214),
                first_save: Some("2022-07-01T14:24:55Z".into()),
                last_save: Some("2026-11-30T16:03:51Z".into()),
                sites: vec![Site {
                    name: self.site.clone(),
                    refno: "24384/10".into(),
                    previous_name: None,
                    paired_refno: None,
                }],
                total: 526,
                added: 526,
                modified: 0,
                deleted: 0,
                hidden_renumbered: 0,
                hidden_coordinate_roundoff: None,
                unassigned: 21,
                warnings: vec!["逐个比较内容".into()],
                items: vec![Row {
                    category: "added".into(),
                    name: "/FIRST-EQUI".into(),
                    noun: "EQUI".into(),
                    old_refno: None,
                    new_refno: Some("24384/11".into()),
                    reasons: vec![],
                }],
                next_cursor: Some(100),
            };
            vm.increment.complete(query.id, Ok(report));
        }
    }

    #[test]
    fn site_choices_accept_single_nodes_and_paired_historical_nodes() {
        let sites: Vec<Site> = serde_json::from_str(
            r#"[
            {"name":"/SITE-A", "refno":"8000/1"},
            {"name":"/SITE-A", "refno":"8000/2", "paired_refno":"8000/1"},
            {"name":"/NEW", "refno":"8000/3", "previous_name":"/OLD"}
        ]"#,
        )
        .unwrap();
        assert_eq!(sites[0].paired_refno, None);
        assert_eq!(sites[1].paired_refno.as_deref(), Some("8000/1"));
        assert_eq!(sites[2].previous_name.as_deref(), Some("/OLD"));
    }

    #[test]
    fn project_dbs_are_available_before_monitoring_and_non_design_statuses_are_ignored() {
        use crate::task_queue::DbnumStatus;

        let mut vm = Vm::default();
        vm.monitoring_off = true;
        vm.design_dbnums = vec![8000, 7997, 8000];
        assert_eq!(State::db_options(&vm, &[]), BTreeSet::from([7997, 8000]));
        let db = |dbnum, noun: &str| DbnumStatus {
            dbnum,
            db_type: noun.to_owned(),
            ..Default::default()
        };
        vm.dbnums = vec![
            db(0, ""),
            db(1, "CATA"),
            DbnumStatus {
                excluded: true,
                ..db(2, "DESI")
            },
            DbnumStatus {
                not_in_project: true,
                ..db(3, "DESI")
            },
            db(4, " isod "),
            db(5, "DESI"),
        ];
        let batch = TaskEntry {
            dbnum: Some(6),
            ..Default::default()
        };
        assert_eq!(
            State::db_options(&vm, &[&batch]),
            BTreeSet::from([4, 5, 6, 7997, 8000])
        );
    }

    #[test]
    fn only_show_applied_increment_windows_even_when_the_model_is_lagging() {
        let mut task: TaskEntry = serde_json::from_str(
            r#"{
            "task_id":"t","kind":"data_batch","state":"partial","dbnum":7352,
            "start_sesno":60,"end_sesno":60,
            "result":{"status":"partial","batch":{"dbnum":7352,"status":"applied",
                "start_sesno":60,"end_sesno":60,"end_sesno_time":"2026-12-01T07:57:33Z"}}
        }"#,
        )
        .unwrap();
        let (from, to, label) = applied_window(&task, 7352).unwrap();
        assert_eq!((from, to), (60, 60));
        assert_eq!(
            label,
            format!(
                "{} · 数据已入库，任务部分完成",
                local_stamp(Some("2026-12-01T07:57:33Z"))
            )
        );
        assert!(applied_window(&task, 7333).is_none());
        task.state = "failed".into();
        assert!(applied_window(&task, 7352).is_none());
        task.state = "succeeded".into();
        assert!(!applied_window(&task, 7352).unwrap().2.contains("部分完成"));
        task.result.as_mut().unwrap().absorbed = true;
        assert!(applied_window(&task, 7352).is_none());
        task.result.as_mut().unwrap().absorbed = false;
        for (dbnum, start, end, status) in [
            (7352, 60, 60, BatchStatus::Skipped),
            (7352, 60, 60, BatchStatus::Failed),
            (7333, 60, 60, BatchStatus::Applied),
            (7352, 59, 60, BatchStatus::Applied),
            (7352, 60, 61, BatchStatus::Applied),
            (7352, 1, 60, BatchStatus::Applied),
        ] {
            if start == 1 {
                task.start_sesno = Some(1);
            }
            let batch = task.result.as_mut().unwrap().batch.as_mut().unwrap();
            (
                batch.dbnum,
                batch.start_sesno,
                batch.end_sesno,
                batch.status,
            ) = (dbnum, start, end, status);
            assert!(applied_window(&task, 7352).is_none());
        }
        task.start_sesno = Some(60);
        task.result.as_mut().unwrap().batch = None;
        assert!(applied_window(&task, 7352).is_none());
    }

    #[test]
    fn coordinate_filter_requires_confirmation_and_keeps_the_pinned_window() {
        let mut vm = Vm::default();
        let mut s = State {
            db: "8000".into(),
            ..Default::default()
        };
        s.test_loaded_page(&mut vm);
        let mut report = vm.increment.result.unwrap().unwrap();
        let vm = Vm::default();
        let exact = s.query(&vm, Some((4, 1214)), 0).unwrap();
        assert!(exact.matches(&report));
        s.ignore_roundoff = true;
        let filtered = s.query(&vm, Some((4, 1214)), 100).unwrap();
        assert_eq!(filtered.window, exact.window);
        assert!(filtered.ignore_coordinate_roundoff);
        assert!(!filtered.matches(&report));
        report.hidden_coordinate_roundoff = Some(0);
        assert!(filtered.matches(&report));
        assert!(!exact.matches(&report));
        s.by_name = false;
        assert!(!s.query(&vm, None, 0).unwrap().ignore_coordinate_roundoff);
    }

    #[test]
    fn name_filter_only_requests_changed_units_and_restores_reference_preference() {
        let vm = Vm::default();
        for units_by_ref in [false, true] {
            let mut s = State {
                db: "8000".into(),
                site: "/A".into(),
                batch: Some((8, 12)),
                units_by_ref,
                ..Default::default()
            };
            s.by_name = true;
            let mut cmds = Vec::new();
            s.submit(&vm, None, 0, &mut cmds);
            let [Cmd::LoadIncrementView(q)] = cmds.as_slice() else {
                panic!("expected one request");
            };
            assert!(q.by_name && q.by_unit);
            assert_eq!(q.window, Window::Batch(8, 12));
            let next = s.query(&vm, Some((7, 12)), 100).unwrap();
            assert!(next.by_name && next.by_unit);
            assert_eq!(next.window, Window::Pinned(7, 12));
            s.by_name = false;
            let restored = s.query(&vm, Some((7, 12)), 0).unwrap();
            assert_eq!((restored.by_name, restored.by_unit), (false, units_by_ref));
            assert_eq!(restored.site, "/A");
        }
    }

    #[test]
    fn follow_only_newly_applied_batches_in_this_db_until_a_window_is_chosen() {
        let task = |db: u32, start: i32, end: i32| -> TaskEntry {
            serde_json::from_value(serde_json::json!({
                "task_id":"fixture", "kind":"data_batch", "state":"partial", "dbnum":db,
                "start_sesno":start, "end_sesno":end,
                "result":{"status":"partial","batch":{
                    "dbnum":db,"status":"applied","start_sesno":start,"end_sesno":end
                }}
            }))
            .unwrap()
        };
        let a = task(8000, 8, 12);
        let b = task(8000, 13, 17);
        let other = task(7333, 8, 200);
        let mut failed = task(8000, 18, 20);
        failed.state = "failed".into();
        let mut s = State {
            db: "8000".into(),
            ..Default::default()
        };
        assert!(!s.follow_applied_batch(&[&a]));
        s.by_name = true;
        assert!(!s.follow_applied_batch(&[&other, &failed]));
        assert!(s.follow_applied_batch(&[&a]));
        assert_eq!(s.batch, Some((8, 12)));
        assert!(!s.follow_applied_batch(&[&a]));
        assert!(s.follow_applied_batch(&[&a, &b, &other, &failed]));
        assert_eq!(s.batch, Some((13, 17)));
        s.explicit_window = true;
        for selected in [Some((8, 12)), None] {
            s.batch = selected;
            assert!(!s.follow_applied_batch(&[&b]));
            assert_eq!(s.batch, selected);
        }
        s.explicit_window = false;
        s.since = "2026-12-01".into();
        assert!(!s.follow_applied_batch(&[&b]));
        assert!(s.batch.is_none());
    }

    #[test]
    fn manual_mode_reads_receipts_only_for_active_name_filter_and_current_project() {
        let mut vm = Vm::default();
        vm.monitoring_off = true;
        vm.project = "P".into();
        let mut s = State {
            db: "8000".into(),
            ..State::default()
        };
        let mut cmds = Vec::new();
        assert!(!s.check_window(&vm, 0.0, true, &mut cmds));
        s.by_name = true;
        assert!(s.check_window(&vm, 0.0, true, &mut cmds));
        let [Cmd::LoadIncrementWindows(check)] = cmds.as_slice() else {
            panic!()
        };
        let applied: TaskEntry = serde_json::from_value(serde_json::json!({
            "task_id":"ok","kind":"data_batch","state":"partial","project":"P","dbnum":8000,
            "start_sesno":8,"end_sesno":12,"result":{"batch":{
                "dbnum":8000,"start_sesno":8,"end_sesno":12,"status":"applied"
            }}
        }))
        .unwrap();
        let mut other = applied.clone();
        other.project = "other".into();
        let mut running = applied.clone();
        running.state = "running".into();
        let update = check.update(12, Some(vec![applied.clone(), other, running]));
        assert_eq!(update.applied, None);
        assert_eq!(update.entries.as_ref().unwrap().len(), 1);
        vm.increment_windows.start(check.id);
        vm.increment_windows
            .complete(check.id + 1, Err("stale".into()));
        assert!(vm.increment_windows.pending);
        vm.increment_windows
            .complete(check.id, Ok(check.update(12, Some(vec![applied]))));
        assert!(vm.increment_windows.current(8000, "other").is_none());
        assert!(vm.increment_windows.current(7333, "P").is_none());
        s.waiting_for_window = None;
        s.submit(&vm, None, 0, &mut cmds);
        assert!(!s.check_window(&vm, 5.0, false, &mut cmds));
        assert!(s.check_window(&vm, 10.0, false, &mut cmds));
        let Some(Cmd::LoadIncrementWindows(next)) = cmds.last() else {
            panic!()
        };
        assert_eq!(next.known, Some(12));
        vm.increment_windows.start(next.id);
        assert!(!s.check_window(&vm, 25.0, false, &mut Vec::new()));
        vm.increment_windows
            .complete(next.id, Ok(next.update(12, None)));
        assert_eq!(
            vm.increment_windows
                .current(8000, "P")
                .unwrap()
                .entries
                .as_ref()
                .unwrap()
                .len(),
            1
        );
        s.explicit_window = true;
        assert!(!s.check_window(&vm, 35.0, true, &mut cmds));
        s.explicit_window = false;
        vm.monitoring_off = false;
        assert!(!s.check_window(&vm, 35.0, true, &mut cmds));
    }

    #[test]
    fn window_dates_and_modes() {
        let vm = Vm::default();
        let mut s = State {
            db: "8000".into(),
            site: " /A ".into(),
            ..Default::default()
        };
        for (by_name, by_unit) in [(false, false), (false, true), (true, false), (true, true)] {
            s.by_name = by_name;
            s.units_by_ref = by_unit;
            let q = s.query(&vm, None, 0).unwrap();
            assert_eq!(
                (q.by_name, q.by_unit, q.site.as_str()),
                (by_name, by_name || by_unit, "/A")
            );
            assert_eq!(
                q.window,
                Window::Time {
                    since: None,
                    until: None
                }
            );
        }
        s.since = "2026-12-01".into();
        s.until = "2026-12-01 00:00".into();
        assert!(s.query(&vm, None, 0).is_err());
        s.until = "2026-12-02 00:00".into();
        assert!(matches!(
            s.query(&vm, None, 0).unwrap().window,
            Window::Time {
                since: Some(_),
                until: Some(_)
            }
        ));
        s.until = "bad".into();
        assert!(s.query(&vm, None, 0).is_err());
        s.batch = Some((4, 7));
        assert_eq!(s.query(&vm, None, 0).unwrap().window, Window::Batch(4, 7));
        let page = s.query(&vm, Some((2, 7)), 100).unwrap();
        assert_eq!((page.window, page.cursor), (Window::Pinned(2, 7), 100));
        s.db = "0".into();
        assert!(s.query(&vm, None, 0).is_err());
    }

    #[test]
    fn repeated_layout_and_fast_toggles_keep_the_resolved_sessions_until_endpoint_reset() {
        let mut vm = Vm::default();
        vm.increment.start(700);
        vm.increment.complete(700, Err("上一份结果".into()));
        let mut s = State {
            db: "8000".into(),
            ..Default::default()
        };
        s.submit(&vm, Some((24, 25)), 0, &mut vec![]);
        let id = s.request.as_ref().unwrap().id;
        assert!(s.response(&vm).is_none());
        assert!(s.response(&vm).is_none());
        assert_eq!(s.pin(None), Some((24, 25)));
        vm.increment.start(id);
        assert!(s.response(&vm).is_none());
        s.units_by_ref = true;
        s.submit(&vm, s.pin(None), 0, &mut vec![]);
        let id = s.request.as_ref().unwrap().id;
        assert_eq!(s.request.as_ref().unwrap().window, Window::Pinned(24, 25));
        vm.increment.start(id);
        vm.increment.complete(id, Err("查询失败".into()));
        assert!(s.response(&vm).is_some());
        vm.increment = Response::default();
        assert!(s.response(&vm).is_none());
        assert!(s.request.is_none());
        s.db = "8001".into();
        s.submit(&vm, None, 0, &mut vec![]);
        vm.namespace = "other".into();
        assert!(s.response(&vm).is_none());
        assert!(s.request.is_none());
    }

    #[test]
    fn stale_response_cannot_replace_current_report() {
        let mut response = Response::default();
        response.start(12);
        response.start(13);
        response.complete(12, Err("旧请求".into()));
        assert!(response.result.is_none());
        response.complete(13, Err("新请求".into()));
        response.complete(12, Err("旧请求".into()));
        assert_eq!(response.result.unwrap().unwrap_err(), "新请求");
    }
}
