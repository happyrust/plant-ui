//! 增量记录里的区间净变化和逐次保存。筛选、配对、交付单元归属和分页均由模型服务计算。
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicUsize, Ordering},
};

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime};
use egui::{ComboBox, RichText, TextEdit, Ui};
use serde::Deserialize;

mod results;
mod saves;
use saves::SaveProgress;

use crate::{
    Cmd, RefU64,
    model_update::BatchStatus,
    style::{
        theme_tokens::Font,
        tokens::{Density, Status, Tokens, space},
        widgets,
    },
    task_queue::{KIND_DATA_BATCH, TaskEntry, Vm},
};

pub const PAGE_SIZE: usize = 100;
static NEXT: AtomicUsize = AtomicUsize::new(1);

#[derive(Debug, Clone, PartialEq)]
pub enum Window {
    All,
    Time {
        since: Option<String>,
        until: Option<String>,
    },
    Batch(u32, u32),
    Pinned(u32, u32),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    #[default]
    Net,
    Saves,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeType {
    Added,
    Modified,
    Deleted,
}

impl ChangeType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "modified",
            Self::Deleted => "deleted",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Added => "新增",
            Self::Modified => "修改",
            Self::Deleted => "删除",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    pub root_refno: Option<String>,
    pub name_contains: String,
    pub noun: String,
    pub change_type: Option<ChangeType>,
    pub view: View,
    pub continuation: Option<String>,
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
            && self.view == report.view
            && (self.view == View::Saves) == report.saves.is_some()
            && self.root_refno == report.root_refno
            && self.name_contains == report.name_contains.as_deref().unwrap_or_default()
            && self.noun == report.noun.as_deref().unwrap_or_default()
            && self.change_type == report.change_type
            && matches!(self.window, Window::All) == report.all_history
            && report.valid_groups()
            && self.by_name == report.by_name
            && self.by_unit == report.by_unit
            && self.ignore_coordinate_roundoff == report.roundoff_applied()
            && match self.window {
                Window::Pinned(a, b) => report.a == Some(a) && report.b == Some(b),
                Window::Batch(from, b) => {
                    report.b == Some(b) && report.a.is_some_and(|a| a > 0 && a < from)
                }
                Window::Time { .. } | Window::All => true,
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
    can_locate: Option<bool>,
    renamed_from: Option<String>,
    renamed_to: Option<String>,
    category: String,
    name: String,
    noun: String,
    old_refno: Option<String>,
    new_refno: Option<String>,
    reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Report {
    #[serde(default)]
    view: View,
    root_refno: Option<String>,
    name_contains: Option<String>,
    noun: Option<String>,
    change_type: Option<ChangeType>,
    #[serde(default)]
    all_history: bool,
    saves: Option<SaveProgress>,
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
    previous: Option<Report>,
    id: u64,
    result: Option<Result<Report, String>>,
}

impl Response {
    pub fn start(&mut self, id: u64) {
        *self = Self {
            id,
            ..Self::default()
        };
    }

    pub fn complete(&mut self, id: u64, result: Result<Report, String>) {
        if id == self.id && self.result.is_none() {
            self.result = Some(result.and_then(|next| {
                if let Some(prev) = self.previous.as_mut() {
                    prev.append_page(next)?;
                    Ok(self.previous.take().unwrap())
                } else {
                    Ok(next)
                }
            }));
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

/// 本地自然日，含今天，截止到明天零点（不含）。不按固定的 24 小时换算。
fn recent_days(today: NaiveDate, days: u32) -> (String, String) {
    let start = today - chrono::Days::new(u64::from(days - 1));
    let end = today + chrono::Days::new(1);
    (start.to_string(), end.to_string())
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

#[derive(Debug)]
struct TreeNode {
    noun: String,
    refno: RefU64,
    name: String,
}

#[derive(Default, Debug)]
pub(crate) struct State {
    tree_node: Option<TreeNode>,
    name_contains: String,
    noun: String,
    change_type: Option<ChangeType>,
    view: View,
    all_history: bool,
    time_chosen: bool,
    result_id: u64,
    // 连续跳过没有命中的扫描段，直到出现下一条匹配、用户取消或已检查完。
    scan_after: Option<usize>,
    run_node_query: bool,
    initialized: bool,
    editing: bool,
    results: results::Results,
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
    pub(crate) fn open_node(&mut self, refno: RefU64, noun: &str, name: &str, dbnum: Option<u32>) {
        let dbnum = dbnum.filter(|n| *n > 0);
        // 时间、名称与查看方式可跨节点复用。批次、游标和在途回执属于旧范围。
        if !self.time_chosen && !self.all_history && self.since.is_empty() && self.until.is_empty()
        {
            (self.since, self.until) = recent_days(Local::now().date_naive(), 7);
        }
        *self = Self {
            initialized: true,
            view: self.view,
            name_contains: std::mem::take(&mut self.name_contains),
            noun: std::mem::take(&mut self.noun),
            change_type: self.change_type,
            all_history: self.all_history,
            time_chosen: true,
            tree_node: Some(TreeNode {
                noun: noun.to_owned(),
                refno,
                name: name.trim().to_owned(),
            }),
            site: refno.to_slash_string(),
            db: dbnum.map(|db| db.to_string()).unwrap_or_default(),
            since: std::mem::take(&mut self.since),
            until: std::mem::take(&mut self.until),
            by_name: self.by_name,
            units_by_ref: self.units_by_ref,
            ignore_roundoff: self.ignore_roundoff,
            explicit_window: true,
            run_node_query: dbnum.is_some(),
            ..Default::default()
        };
    }

    pub(crate) fn is_tree_node(&self, refno: RefU64) -> bool {
        self.tree_node
            .as_ref()
            .is_some_and(|site| site.refno == refno)
    }

    pub(crate) fn wants_list_space(&self, vm: &Vm, expanded: bool) -> bool {
        // 修改条件会立即作废旧请求。保留编辑时的底栏高度，避免输入框在敲字时跳走。
        if self.editing {
            return expanded;
        }
        // 换页、重新配对或切换查看方式时，沿用当前高度直到拿到最终结果。
        let Some(q) = &self.request else {
            return self.run_node_query && expanded;
        };
        if q.id != vm.increment.id || vm.increment.result.is_none() {
            return expanded;
        }
        if q.continuation.is_some() && vm.increment.previous.is_some() {
            return true;
        }
        match &vm.increment.result {
            Some(Ok(r)) if q.by_name && q.site == self.site && self.paired_name(r).is_some() => {
                expanded
            }
            Some(Ok(r)) => !r.items.is_empty() || r.continuation().is_some(),
            _ => false,
        }
    }

    pub(crate) fn node_caption(&self) -> Option<String> {
        let node = self.tree_node.as_ref()?;
        if node.name.is_empty() {
            Some(format!("{} {}", node.noun, self.site))
        } else {
            Some(format!("{} {} · {}", node.noun, node.name, self.site))
        }
    }

    // 同一 SITE 被删后同名重建时，精确参考号只覆盖一端。只有服务端在
    // 同一会话对明确给出唯一配对时，才把树选中的新根扩展到历史旧根。
    fn paired_name<'a>(&self, report: &'a Report) -> Option<&'a str> {
        self.tree_node
            .as_ref()
            .filter(|n| n.noun.eq_ignore_ascii_case("SITE"))?;
        let site = report.sites.iter().find(|s| s.refno == self.site)?;
        site.paired_refno.as_ref()?;
        (!site.name.is_empty() && site.name != self.site && site.previous_name.is_none())
            .then_some(site.name.as_str())
    }

    fn show_units(&self) -> bool {
        self.by_name || self.units_by_ref
    }

    fn follows_latest(&self) -> bool {
        self.by_name
            && self.view == View::Net
            && !self.all_history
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
        } else if self.all_history {
            Window::All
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
        let root_refno = self
            .tree_node
            .as_ref()
            .filter(|n| !n.noun.eq_ignore_ascii_case("SITE"))
            .map(|n| n.refno.to_slash_string());
        Ok(Query {
            site: if root_refno.is_some() {
                String::new()
            } else {
                self.site.trim().to_owned()
            },
            root_refno,
            name_contains: self.name_contains.trim().to_owned(),
            noun: self.noun.trim().to_ascii_uppercase(),
            change_type: self.change_type,
            view: self.view,
            continuation: None,
            id: NEXT.fetch_add(1, Ordering::Relaxed) as u64,
            dbnum,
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
        let paired = self
            .request
            .as_ref()
            .filter(|q| self.by_name && pin.is_some() && q.id == vm.increment.id)
            .and_then(|_| vm.increment.result.as_ref()?.as_ref().ok())
            .filter(|report| report.a.zip(report.b) == pin)
            .and_then(|report| self.paired_name(report));
        self.error = None;
        self.request = None;
        self.editing = false;
        self.results = results::Results::default();
        match self.query(vm, pin, cursor) {
            Ok(mut q) => {
                if let Some(name) = paired {
                    q.site = name.to_owned();
                }
                self.result_id = q.id;
                self.scan_after = (q.view == View::Saves).then_some(0);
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

    fn show_range(&self, ui: &mut Ui, t: &Tokens, d: Density, r: &Report) {
        let first = local_stamp(r.first_save.as_deref());
        let last = local_stamp(r.last_save.as_deref());
        let range = match (self.since.trim(), self.until.trim()) {
            _ if self.all_history => "全部历史".to_owned(),
            ("", "") if r.a.is_none() => "最近一次保存".to_owned(),
            ("", "") if first == last => format!("实际保存 {first}"),
            ("", "") => format!(
                "实际保存 {} – {}",
                first.get(..16).unwrap_or(&first),
                last.get(..16).unwrap_or(&last)
            ),
            (since, "") => format!("从 {since} 起"),
            ("", until) => format!("{until} 之前"),
            (since, until) => format!("{since} 至 {until}（不含）"),
        };
        ui.label(
            RichText::new(range)
                .font(Font::body(d))
                .color(t.text_secondary),
        )
        .on_hover_text(format!("实际保存时间 {first} – {last}"));
        if let Some((a, b)) = r.a.zip(r.b) {
            ui.label(
                RichText::new(format!("保存 {a} → {b}"))
                    .font(Font::body(d))
                    .color(t.text_secondary),
            );
        }
        if self.tree_node.is_none() {
            let site = if self.site.trim().is_empty() {
                "全部 SITE"
            } else {
                self.site.trim()
            };
            ui.add(egui::Label::new(RichText::new(site).color(t.accent_strong)).truncate());
        } else if self
            .request
            .as_ref()
            .is_some_and(|q| q.root_refno.is_none() && q.site != self.site)
        {
            ui.label(
                RichText::new("同名 SITE 两端")
                    .font(Font::body(d))
                    .color(t.accent_strong),
            );
        }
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
        let report = result.and_then(|r| r.as_ref().ok()).or_else(|| {
            self.request
                .as_ref()
                .filter(|q| q.id == vm.increment.id && q.continuation.is_some())
                .and(vm.increment.previous.as_ref())
        });
        let pin = self.pin(report);
        let mut edited = false;
        let mut submit = std::mem::take(&mut self.run_node_query);
        let mut toggle = false;
        let mut roundoff_changed = false;
        let mut retry = false;
        let mut cancelled = false;
        ui.spacing_mut().item_spacing.y = d.px(space::S1);
        ui.add_space(d.px(space::S1));
        // 查到结果后让出底栏空间。换页和切换口径不展开表单。
        let collapsed =
            !self.editing && (report.is_some() || (self.request.is_some() && result.is_none()));
        if !collapsed {
            if !self.time_chosen
                && !self.initialized
                && self.since.is_empty()
                && self.until.is_empty()
                && self.batch.is_none()
                && !self.all_history
            {
                (self.since, self.until) = recent_days(Local::now().date_naive(), 7);
                self.time_chosen = true;
                self.explicit_window = true;
            }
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
                    if self.tree_node.is_none() {
                        self.site.clear();
                    }
                    self.batch = None;
                    self.explicit_window = self.tree_node.is_some();
                }
                let tree_scope = self
                    .tree_node
                    .as_ref()
                    .is_some_and(|n| !n.noun.eq_ignore_ascii_case("SITE"));
                ui.label(if tree_scope {
                    "当前节点及后代"
                } else {
                    "SITE 节点"
                });
                if ui
                    .add(
                        TextEdit::singleline(&mut self.site)
                            .interactive(!tree_scope)
                            .hint_text("全部 · 名称或参考号")
                            .desired_width(d.px(142.0)),
                    )
                    .changed()
                {
                    self.tree_node = None;
                    edited = true;
                }
                if tree_scope && ui.button("清除节点").clicked() {
                    self.tree_node = None;
                    self.site.clear();
                    edited = true;
                }
                if let Some(r) =
                    report.filter(|r| Some(r.dbnum) == self.db.parse().ok() && !r.sites.is_empty())
                {
                    let before = self.site.clone();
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
                    if self.site != before {
                        self.tree_node = None;
                    }
                }
                let mut picked = false;
                let mut auto = false;
                let following = self.follows_latest();
                let label = self.batch.map_or_else(
                    || {
                        if self.all_history {
                            "全部历史"
                        } else if self.since.is_empty() && self.until.is_empty() {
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
                            && self.view == View::Net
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
                                    && !self.all_history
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
                    self.time_chosen = true;
                    self.all_history = false;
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
                        self.time_chosen = true;
                        self.all_history = false;
                        self.explicit_window = self.tree_node.is_some();
                        edited = true;
                    }
                }
                {
                    ui.add_space(d.px(space::S2));
                    for (text, days) in [("今天", 1), ("近 7 天", 7), ("近 30 天", 30)] {
                        if ui
                            .button(text)
                            .on_hover_text("按本地自然日填写，包含今天")
                            .clicked()
                        {
                            self.all_history = false;
                            self.time_chosen = true;
                            (self.since, self.until) = recent_days(Local::now().date_naive(), days);
                            self.batch = None;
                            self.explicit_window = true;
                            edited = true;
                        }
                    }
                    if ui
                        .selectable_label(self.all_history, "全部历史")
                        .on_hover_text("从首次可比较的保存查到最新已入库保存")
                        .clicked()
                    {
                        self.all_history = true;
                        self.time_chosen = true;
                        self.since.clear();
                        self.until.clear();
                        self.batch = None;
                        self.explicit_window = true;
                        edited = true;
                    }
                    if ui.button("清空时间").clicked() {
                        self.all_history = false;
                        self.time_chosen = true;
                        self.since.clear();
                        self.until.clear();
                        self.batch = None;
                        self.explicit_window = self.tree_node.is_some();
                        edited = true;
                    }
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if !collapsed {
                ui.label("名称筛选");
                let name = ui.add(
                    TextEdit::singleline(&mut self.name_contains)
                        .hint_text("跨页匹配新旧名称")
                        .desired_width(d.px(173.)),
                );
                edited |= name.changed();
                submit |= name.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.label("构件类型");
                let noun = ui
                    .add(
                        TextEdit::singleline(&mut self.noun)
                            .hint_text("全部类型")
                            .desired_width(d.px(84.)),
                    )
                    .on_hover_text("按完整类型匹配，例如 EQUI、PIPE 或 BRAN");
                edited |= noun.changed();
                submit |= noun.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ComboBox::from_id_salt("increment-nouns")
                    .width(d.px(32.))
                    .selected_text("")
                    .show_ui(ui, |ui| {
                        let mut nouns: BTreeSet<&str> = [
                            "EQUI", "PIPE", "BRAN", "HANG", "SUPPO", "BOX", "VALV", "ELBO", "ZONE",
                            "SITE",
                        ]
                        .into_iter()
                        .collect();
                        if let Some(r) = report {
                            nouns.extend(
                                r.items
                                    .iter()
                                    .map(|row| row.noun.as_str())
                                    .filter(|s| !s.is_empty()),
                            );
                        }
                        edited |= ui
                            .selectable_value(&mut self.noun, String::new(), "全部类型")
                            .changed();
                        for noun in nouns {
                            edited |= ui
                                .selectable_value(&mut self.noun, noun.to_owned(), noun)
                                .changed();
                        }
                    })
                    .response
                    .on_hover_text("选择常用类型或本次结果中的类型");
                ui.label("变化");
                ComboBox::from_id_salt("increment-change-type")
                    .width(d.px(80.))
                    .selected_text(self.change_type.map_or("全部", ChangeType::label))
                    .show_ui(ui, |ui| {
                        edited |= ui
                            .selectable_value(&mut self.change_type, None, "全部")
                            .changed();
                        for kind in [ChangeType::Added, ChangeType::Modified, ChangeType::Deleted] {
                            edited |= ui
                                .selectable_value(&mut self.change_type, Some(kind), kind.label())
                                .changed();
                        }
                    });
                if (!self.name_contains.is_empty()
                    || !self.noun.is_empty()
                    || self.change_type.is_some())
                    && ui.button("清空条件").clicked()
                {
                    self.name_contains.clear();
                    self.noun.clear();
                    self.change_type = None;
                    edited = true;
                }
            }
            if collapsed && ui.add(widgets::button(t, d, "修改筛选")).clicked() {
                self.editing = true;
            }
            if collapsed && !self.name_contains.trim().is_empty() {
                ui.add(
                    egui::Label::new(format!("名称含「{}」", self.name_contains.trim())).truncate(),
                )
                .on_hover_text(&self.name_contains);
            }
            if collapsed {
                if !self.noun.trim().is_empty() {
                    ui.label(format!("类型 {}", self.noun.trim().to_ascii_uppercase()));
                }
                if let Some(kind) = self.change_type {
                    ui.label(kind.label());
                }
            }
            toggle |= ui
                .selectable_value(&mut self.view, View::Net, "区间净变化")
                .on_hover_text("比较首尾两次保存的差异")
                .changed();
            toggle |= ui
                .selectable_value(&mut self.view, View::Saves, "逐次保存")
                .on_hover_text("按保存时间倒序保留中间变化")
                .changed();
            toggle |= ui
                .checkbox(&mut self.by_name, "按名称配对")
                .on_hover_text("只读筛选，按名称配对并去掉纯换号，只显示变化的最小交付单元")
                .changed();
            if self.by_name {
                ui.label(
                    RichText::new("仅看最小交付单元")
                        .font(Font::body(d))
                        .color(t.accent_strong),
                )
                .on_hover_text("按名称配对，自动忽略只有参考号变化的记录");
                roundoff_changed = ui
                    .checkbox(&mut self.ignore_roundoff, "忽略坐标尾差")
                    .on_hover_text("仅隐藏全部变化都在坐标浮点末位的记录，保留尺寸和方向变化")
                    .changed();
            } else {
                self.ignore_roundoff = false;
                toggle |= ui
                    .checkbox(&mut self.units_by_ref, "按最小交付单元查看")
                    .changed();
            }
            let busy = self.waiting_for_window.is_some()
                || self.request.is_some() && result.is_none() && !self.editing;
            if busy && ui.button("取消查询").clicked() {
                self.waiting_for_window = None;
                self.scan_after = None;
                if let Some(q) = self.request.take() {
                    cmds.push(Cmd::CancelIncrementView(q.id));
                    if q.continuation.is_some() && report.is_some() {
                        self.request = Some(q);
                    }
                }
                self.error = None;
                cancelled = true;
                return;
            }
            if !collapsed && ui.button("重置").clicked() {
                (self.since, self.until) = recent_days(Local::now().date_naive(), 7);
                self.batch = None;
                self.time_chosen = true;
                self.all_history = false;
                self.explicit_window = true;
                self.name_contains.clear();
                self.noun.clear();
                self.change_type = None;
                self.view = View::Net;
                self.units_by_ref = false;
                self.by_name = false;
                self.ignore_roundoff = false;
                edited = true;
                submit = true;
            }
            if !collapsed || busy {
                let failed = !edited && matches!(result, Some(Err(_)));
                let label = if failed { "重试" } else { "查询" };
                if ui
                    .add_enabled(!busy, widgets::button(t, d, label).primary().loading(busy))
                    .on_disabled_hover_text("正在查询")
                    .clicked()
                {
                    retry = failed;
                    submit = true;
                }
                if report.is_some() && ui.button("收起筛选").clicked() {
                    self.editing = false;
                }
            } else if let Some(r) = report {
                self.show_range(ui, t, d, r);
            }
        });
        if cancelled {
            return;
        }
        if !collapsed && self.error.is_none() && !matches!(result, Some(Err(_))) {
            if self.tree_node.is_some() && self.db.trim().is_empty() {
                ui.colored_label(t.warn, "当前节点缺少库号，请选择或输入所属 DB 号。");
            } else if self.tree_node.is_some() {
                ui.colored_label(
                    t.text_secondary,
                    "按本地保存时间查询当前节点及全部后代。名称、类型和变化筛选覆盖全部结果。",
                );
            } else {
                ui.colored_label(
                    t.text_secondary,
                    "名称、类型和变化筛选覆盖全部结果。按名称配对只显示变化的最小交付单元，隐藏纯换号。",
                );
            }
        }
        if retry && let Some(q) = &self.request {
            if q.continuation.is_some() {
                self.repeat_page(vm, cmds);
                return;
            }
            self.submit(vm, pin, q.cursor, cmds);
            return;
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
            query_error(ui, t, d, "请检查筛选条件", e);
            return;
        }
        let Some(q) = &self.request else {
            return;
        };
        // 直接勾选按名称时可能还没取过两端的 SITE 表。先据精确节点确认
        // 配对，再按同一会话对补查，期间不显示仅覆盖新根的中间结果。
        if q.by_name
            && q.site == self.site
            && pin.is_some()
            && report.and_then(|r| self.paired_name(r)).is_some()
        {
            self.submit(vm, pin, 0, cmds);
            return;
        }
        let (query_id, cursor) = (self.result_id, q.cursor);
        if !self.editing
            && let Some(Ok(r)) = result
            && let Some(from) = self.scan_after
        {
            if r.items.len() == from && r.continuation().is_some() {
                self.load_more(vm, r, cmds);
                ui.spinner();
                return;
            }
            self.scan_after = None;
        }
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
                ui.horizontal(|ui| {
                    ui.spinner();
                    if let Some(s) = report.and_then(|r| r.saves.as_ref()) {
                        ui.label(format!(
                            "已检查 {} / {} 次保存，正在加载明细…",
                            s.checked, s.total
                        ));
                    } else {
                        ui.label("正在读取历史保存并比较…");
                    }
                });
            }
            Some(Err(e)) => {
                if let Some(previous) = report {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            t.warn,
                            format!("续查失败，已保留 {} 条记录", previous.items.len()),
                        )
                        .on_hover_text(e);
                        if ui.button("重试续查").clicked() {
                            self.repeat_page(vm, cmds);
                        }
                        if ui.button("重新查询").clicked() {
                            self.submit(vm, None, 0, cmds);
                        }
                    });
                    ui.push_id(("increment-query", query_id), |ui| {
                        if self
                            .results
                            .show(ui, t, d, previous, cursor, cmds)
                            .is_some()
                        {
                            self.repeat_page(vm, cmds);
                        }
                    });
                } else {
                    query_error(ui, t, d, "增量查询失败", e);
                }
            }
            // 紧凑底栏编辑条件时只显示表单，避免旧结果的工具栏被截在底边。
            Some(Ok(_)) if self.editing && ui.available_height() < d.px(95.) => {}
            Some(Ok(r)) => {
                let page = ui
                    .push_id(("increment-query", query_id), |ui| {
                        self.results.show(ui, t, d, r, cursor, cmds)
                    })
                    .inner;
                if let Some(cursor) = page {
                    if r.view == View::Saves {
                        self.scan_after = Some(r.items.len());
                        self.load_more(vm, r, cmds);
                    } else {
                        self.submit(vm, pin, cursor, cmds);
                    }
                }
            }
        }
    }
}

// 默认底栏留给反馈的空间只有一行，先显示可操作的原因。
fn query_error(ui: &mut Ui, t: &Tokens, d: Density, title: &str, detail: &str) {
    if ui.available_height() < d.px(52.) {
        ui.add(egui::Label::new(RichText::new(detail).color(t.danger)).truncate())
            .on_hover_text(detail);
    } else {
        widgets::notice(ui, t, d, Status::Error, title, detail);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl State {
        pub(crate) fn test_loaded_page(&mut self, vm: &mut Vm) {
            self.db = "8000".into();
            self.since.clear();
            self.until.clear();
            self.by_name = true;
            self.explicit_window = true;
            self.tree_node = None;
            self.site = "/SITE-A".into();
            self.submit(vm, Some((4, 1214)), 0, &mut vec![]);
            let query = self.request.as_ref().unwrap();
            assert_eq!(query.dbnum, 8000);
            assert!(query.by_name && query.by_unit);
            vm.increment.start(query.id);
            let report = Report {
                view: View::Net,
                root_refno: None,
                name_contains: None,
                noun: None,
                change_type: None,
                saves: None,
                all_history: false,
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
                    can_locate: None,
                    renamed_from: None,
                    renamed_to: None,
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
    fn tree_node_does_not_guess_a_missing_db_or_reuse_the_other_sites_batch() {
        let site = RefU64::from_two_nums(24384, 103641);
        let mut vm = Vm::default();
        vm.monitoring_off = true;
        vm.design_dbnums = vec![7333, 8000];
        let mut state = State {
            db: "7333".into(),
            batch: Some((5, 17)),
            by_name: true,
            ..Default::default()
        };
        state.submit(&vm, None, 100, &mut vec![]);
        let stale = state.request.as_ref().unwrap().id;
        vm.increment.start(stale);
        state.open_node(site, "SITE", "/SAME", None);
        assert!(state.initialized && state.db.is_empty() && state.request.is_none());
        assert!(state.query(&vm, None, 0).is_err());
        assert!(!state.run_node_query && !state.follows_latest());
        assert_eq!(
            state.node_caption().as_deref(),
            Some("SITE /SAME · 24384/103641")
        );
        vm.increment.complete(stale, Err("上一库结果".into()));
        assert!(state.response(&vm).is_none());
        state.db = "8000".into();
        let q = state.query(&vm, None, 0).unwrap();
        assert_eq!(q.site, "24384/103641");
        assert_eq!(q.dbnum, 8000);
        assert!(matches!(
            q.window,
            Window::Time {
                since: Some(_),
                until: Some(_)
            }
        ));
        assert!(q.by_unit && q.by_name && q.cursor == 0);
    }

    #[test]
    fn tree_node_switch_keeps_time_and_comparison_and_drops_old_pagination() {
        let mut vm = Vm::default();
        vm.project = "P".into();
        vm.mdb = "/ALL".into();
        vm.namespace = "1516".into();
        let mut state = State {
            db: "8000".into(),
            by_name: true,
            ignore_roundoff: true,
            since: "2026-10-28T18:34:00+08:00".into(),
            until: "2026-11-04T16:25:00+08:00".into(),
            ..Default::default()
        };
        let window = state.query(&vm, None, 0).unwrap().window;
        state.submit(&vm, Some((999, 1945)), 100, &mut vec![]);
        let old_id = state.request.as_ref().unwrap().id;
        vm.increment.start(old_id);
        state.open_node(RefU64::from_two_nums(24381, 2), "SITE", "/B", Some(7997));
        assert!(state.run_node_query && !state.follows_latest());
        assert_eq!(state.pin(None), None);
        state.submit(&vm, None, 0, &mut vec![]);
        let q = state.request.as_ref().unwrap();
        assert_eq!(q.dbnum, 7997);
        assert_eq!(q.site, "24381/2");
        assert_eq!(q.window, window);
        assert!(q.by_name && q.by_unit && q.ignore_coordinate_roundoff && q.cursor == 0);
        assert_eq!(
            (&q.project, &q.mdb, &q.namespace),
            (&vm.project, &vm.mdb, &vm.namespace)
        );
        vm.increment.start(q.id);
        vm.increment.complete(old_id, Err("上一 SITE".into()));
        assert!(state.response(&vm).is_none());
    }

    #[test]
    fn tree_node_pairs_only_confirmed_rebuilds_for_the_same_window() {
        let mut vm = Vm::default();
        let mut state = State {
            db: "8000".to_owned(),
            ..Default::default()
        };
        state.test_loaded_page(&mut vm);
        let mut report = vm.increment.result.take().unwrap().unwrap();
        report.sites[0].paired_refno = Some("24384/9".into());
        state.open_node(
            RefU64::from_two_nums(24384, 10),
            "SITE",
            "/SITE-A",
            Some(8000),
        );
        state.submit(&vm, None, 0, &mut vec![]);
        let first = state.request.as_ref().unwrap();
        assert_eq!(first.site, "24384/10");
        vm.increment.start(first.id);
        vm.increment.complete(first.id, Ok(report.clone()));
        state.submit(&vm, Some((4, 1214)), 0, &mut vec![]);
        let paired = state.request.as_ref().unwrap();
        assert_eq!(paired.site, "/SITE-A");
        assert!(paired.by_name && paired.by_unit);
        vm.increment.start(paired.id);
        vm.increment.complete(paired.id, Ok(report.clone()));
        state.submit(&vm, Some((4, 1214)), 100, &mut vec![]);
        let next = state.request.as_ref().unwrap();
        assert_eq!(next.site, "/SITE-A");
        assert_eq!(next.cursor, 100);
        state.by_name = false;
        assert_eq!(
            state.query(&vm, Some((4, 1214)), 0).unwrap().site,
            "24384/10"
        );
        report.sites[0].paired_refno = None;
        assert!(state.paired_name(&report).is_none());
        report.sites[0].paired_refno = Some("24384/9".into());
        state.tree_node = None;
        assert!(state.paired_name(&report).is_none());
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
    fn shortcuts_use_whole_local_days_across_years_and_leap_days() {
        let today = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        assert_eq!(
            recent_days(today, 7),
            ("2025-12-26".into(), "2026-01-02".into())
        );
        let leap = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        assert_eq!(
            recent_days(leap, 1),
            ("2024-02-29".into(), "2024-03-01".into())
        );
        assert_eq!(
            recent_days(leap, 30),
            ("2024-01-31".into(), "2024-03-01".into())
        );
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
    fn loading_keeps_list_height_and_empty_results_restore_it() {
        let mut vm = Vm::default();
        let mut state = State {
            db: "8000".into(),
            ..Default::default()
        };
        state.test_loaded_page(&mut vm);
        assert!(state.wants_list_space(&vm, false));
        state.submit(&vm, Some((4, 1214)), PAGE_SIZE, &mut vec![]);
        assert!(state.wants_list_space(&vm, true));
        assert!(!state.wants_list_space(&vm, false));
        let mut report = vm.increment.result.take().unwrap().unwrap();
        vm.increment.start(state.request.as_ref().unwrap().id);
        assert!(state.wants_list_space(&vm, true));
        report.items.clear();
        report.total = 0;
        vm.increment.complete(vm.increment.id, Ok(report));
        assert!(!state.wants_list_space(&vm, true));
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
    #[test]
    fn node_initial_range_and_switch_preserve_explicit_intent_and_reject_old_servers() {
        let mut state = State::default();
        let mut vm = Vm::default();
        let zone = RefU64::from_two_nums(24384, 11);
        state.open_node(zone, "ZONE", "/Z", Some(8000));
        assert!(state.run_node_query);
        assert_eq!(
            (state.since.clone(), state.until.clone()),
            recent_days(Local::now().date_naive(), 7)
        );
        state.name_contains = "  PUMP A  ".into();
        state.noun = " equi ".into();
        state.change_type = Some(ChangeType::Modified);
        state.view = View::Saves;
        state.all_history = true;
        state.since.clear();
        state.until.clear();
        let q = state.query(&vm, None, 0).unwrap();
        assert_eq!(q.root_refno.as_deref(), Some("24384/11"));
        assert!(q.site.is_empty());
        assert_eq!(q.name_contains, "PUMP A");
        assert_eq!(q.window, Window::All);
        let mut dummy = State::default();
        dummy.test_loaded_page(&mut vm);
        let old = vm.increment.result.take().unwrap().unwrap();
        assert!(!q.matches(&old));
        state.open_node(RefU64::from_two_nums(24384, 13), "VALV", "/V", Some(8000));
        let next = state.query(&vm, None, 0).unwrap();
        assert_eq!(next.root_refno.as_deref(), Some("24384/13"));
        assert_eq!(next.name_contains, q.name_contains);
        assert_eq!(next.noun, "EQUI");
        assert_eq!(next.change_type, Some(ChangeType::Modified));
        assert_eq!(next.view, View::Saves);
        assert_eq!(next.window, Window::All);
        assert!(next.continuation.is_none());
    }
    #[test]
    fn editing_filters_preserves_dock_height_even_after_dropping_the_old_query() {
        let mut vm = Vm::default();
        let mut state = State::default();
        state.test_loaded_page(&mut vm);
        assert!(state.wants_list_space(&vm, false));
        state.editing = true;
        state.request = None;
        state.name_contains = "LNR".into();
        assert!(state.wants_list_space(&vm, true));
        assert!(!state.wants_list_space(&vm, false));
        state.submit(&vm, None, 0, &mut vec![]);
        assert!(!state.editing);
        assert!(state.wants_list_space(&vm, true));
    }
    #[test]
    fn rejects_unfiltered_and_mismatched_replies() {
        let mut vm = Vm::default();
        let mut state = State::default();
        state.test_loaded_page(&mut vm);
        let mut query = state.request.clone().unwrap();
        let mut report = vm.increment.result.take().unwrap().unwrap();
        query.noun = "EQUI".into();
        query.change_type = Some(ChangeType::Modified);
        assert!(!query.matches(&report));
        report.noun = Some("EQUI".into());
        assert!(!query.matches(&report));
        report.change_type = Some(ChangeType::Modified);
        assert!(query.matches(&report));
        query.change_type = Some(ChangeType::Deleted);
        assert!(!query.matches(&report));
    }
}
