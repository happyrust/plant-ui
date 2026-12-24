use crate::{
    Cmd, RefU64,
    room_range::*,
    room_tree::*,
    style::tokens::Tokens,
    vm::{RoomTreeVm, RoomVm, WorkbenchVm},
};
use egui::{RichText, Ui};
use std::collections::{BTreeMap, HashSet};

pub(super) mod along;
pub(super) struct Form {
    along: along::Panel,
    draft: Query,
    point: [String; 3],
    id: String,
    selected: Option<RefU64>,
    line: bool,
    from_id: bool,
    mini: bool,
    search: String,
    rooms: String,
    empty: bool,
    by_db: bool,
    input: u64,
    generation: u64,
    expanded: HashSet<RoomNodeId>,
    applied: u64,
    message: String,
    compact: bool,
    all_results: bool,
    scope_key: Option<(u64, String, bool)>,
    matches: Vec<usize>,
    filtered: Option<BulkScope>,
    copy_result: Option<(usize, String)>,
}
impl Default for Form {
    fn default() -> Self {
        Self {
            along: Default::default(),
            draft: Query::default(),
            point: Default::default(),
            id: String::new(),
            selected: None,
            line: false,
            from_id: false,
            mini: false,
            search: String::new(),
            rooms: String::new(),
            empty: false,
            by_db: false,
            input: 0,
            generation: 0,
            expanded: HashSet::new(),
            applied: 0,
            message: String::new(),
            compact: false,
            all_results: false,
            scope_key: None,
            matches: Vec::new(),
            filtered: None,
            copy_result: None,
        }
    }
}
fn dispatch(cmds: &mut Vec<Cmd>, a: Action) {
    cmds.push(Cmd::Spatial(a))
}
fn scene(cmds: &mut Vec<Cmd>, op: Op, ids: Vec<RefU64>, focus: Option<Aabb>) {
    if !ids.is_empty() {
        dispatch(cmds, Action::Scene(Targets { op, ids, focus }))
    }
}
fn copy_button(ui: &mut Ui, label: &str, ids: &[RefU64], result: &mut Option<(usize, String)>) {
    let name = format!("复制{label}编号 {}", ids.len());
    if ui
        .add_enabled(!ids.is_empty(), egui::Button::new(name).small())
        .clicked()
    {
        let text = ids
            .iter()
            .map(|r| r.to_slash_string())
            .collect::<Vec<_>>()
            .join("\n");
        ui.ctx().copy_text(text.clone());
        *result = Some((ids.len(), text));
    }
}

fn copy_status(ui: &mut Ui, result: &mut Option<(usize, String)>) {
    if let Some((count, text)) = result {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("已请求复制 {count} 个构件编号"));
            if button(ui, "关闭提示") {
                *count = 0;
            }
        });
        ui.collapsing("未复制成功？手动选择编号", |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut text.as_str())
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
        });
        if *count == 0 {
            *result = None;
        }
    }
}
fn button(ui: &mut Ui, label: &str) -> bool {
    ui.small_button(label).clicked()
}
impl Form {
    fn query(&self) -> Result<Query, String> {
        let mut q = self.draft.clone();
        q.page = 1;
        q.origin = if q.nearby && self.from_id {
            Origin::Object(parse_id(&self.id).ok_or("请输入有效的构件编号")?, self.line)
        } else if let Some(r) = self.selected.filter(|_| !q.nearby) {
            Origin::Selected(r)
        } else {
            Origin::Point(
                self.point
                    .clone()
                    .map(|v| v.trim().parse().unwrap_or(f64::NAN)),
            )
        };
        q.validate()?;
        Ok(q)
    }
    fn origin(&mut self, ui: &mut Ui, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
        let q = &mut self.draft;
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_value(&mut q.nearby, false, "查看范围")
                .clicked()
            {
                self.selected = None;
                self.from_id = false;
                q.sort = Sort::Spec;
            }
            if ui
                .selectable_value(&mut q.nearby, true, "查看周边物项")
                .clicked()
            {
                self.from_id = true;
                self.selected = None;
                q.sort = Sort::Distance;
            }
        });
        if q.nearby {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.from_id, true, "构件编号");
                ui.selectable_value(&mut self.from_id, false, "通过坐标");
            });
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    vm.selection.primary().is_some(),
                    egui::Button::new("使用当前选中"),
                )
                .clicked()
            {
                if q.nearby {
                    self.from_id = true;
                    self.id = vm.selection.primary().unwrap().to_string()
                } else {
                    self.selected = vm.selection.primary()
                }
            }
            let pick_id = q.nearby && self.from_id;
            if vm.room_range.picking.is_some() {
                if button(ui, "取消拾取") {
                    dispatch(cmds, Action::Pick(None))
                }
                ui.weak("点击模型表面，Esc 取消");
            } else if ui
                .button(if pick_id {
                    "拾取构件"
                } else {
                    "拾取中心"
                })
                .clicked()
            {
                dispatch(cmds, Action::Pick(Some(pick_id)))
            }
        });
        if q.nearby && self.from_id {
            ui.add(
                egui::TextEdit::singleline(&mut self.id)
                    .desired_width(f32::INFINITY)
                    .hint_text("编号，如 24381/145018"),
            );
            ui.checkbox(&mut self.line, "沿管道中心线查询")
                .on_hover_text("仅适用于 BRAN。默认按完整子树包围盒量距，排除源构件及其子树");
        } else if let Some(r) = self.selected.filter(|_| !q.nearby) {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("子树中心 · {r}"));
                if button(ui, "手输坐标") {
                    self.selected = None
                }
            });
        } else {
            ui.weak("世界坐标（毫米）");
            ui.horizontal(|ui| {
                let w = ((ui.available_width() - 2. * ui.spacing().item_spacing.x) / 3.).max(34.);
                for (v, k) in self.point.iter_mut().zip(["X", "Y", "Z"]) {
                    ui.add(egui::TextEdit::singleline(v).desired_width(w).hint_text(k));
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut q.cube, false, "球形");
            ui.selectable_value(&mut q.cube, true, "立方体");
            ui.label(if q.cube { "半边长" } else { "半径" });
            ui.add(
                egui::DragValue::new(&mut q.metres)
                    .range(0.001..=100.)
                    .speed(0.01)
                    .fixed_decimals(3)
                    .suffix(" 米"),
            );
        });
        ui.horizontal(|ui| {
            for m in [1., 5., 10., 50.] {
                ui.selectable_value(&mut q.metres, m, format!("{m} m"));
            }
        });
        ui.add(
            egui::Slider::new(&mut q.metres, 0.001..=100.)
                .logarithmic(true)
                .show_value(false)
                .max_decimals(3),
        );
        ui.horizontal_wrapped(|ui| {
            if vm.room_range.query.is_none() {
                ui.selectable_value(&mut q.list, false, "房间层级");
                ui.selectable_value(&mut q.list, true, "构件列表");
            }
            if !q.list {
                ui.checkbox(&mut q.intersections, "包含相交房间")
                    .on_hover_text("同时查找经过范围但未命中构件的房间");
            }
        });
    }
    fn filters(&mut self, ui: &mut Ui, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
        let q = &mut self.draft;
        let r = &vm.room_range;
        if q.list {
            ui.horizontal_wrapped(|ui| {
                ui.label("每页");
                ui.add(egui::DragValue::new(&mut q.size).range(1..=1000));
                if r.query.is_none() {
                    sort(ui, &mut q.sort);
                }
            });
        }
        ui.label("房间筛选");
        if matches!(vm.room_tree, RoomTreeVm::Idle) {
            cmds.push(Cmd::RoomTree(RoomTreeAction::Load))
        }
        let field = ui.add(
            egui::TextEdit::singleline(&mut self.rooms)
                .desired_width(f32::INFINITY)
                .hint_text("搜索房间号、名称、编号，回车添加"),
        );
        let term = self
            .rooms
            .trim()
            .to_lowercase()
            .replace('/', "_")
            .trim_start_matches('=')
            .to_owned();
        if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !term.is_empty() {
            let mut count = 0;
            for room in &r.catalog {
                if (room.room_num.eq_ignore_ascii_case(&term) || room.refno == term)
                    && let Some(id) = parse_id(&room.refno)
                {
                    count += 1;
                    if !q.rooms.contains(&id) {
                        q.rooms.push(id)
                    }
                }
            }
            self.message = if count == 0 {
                "查无此房间".into()
            } else {
                self.rooms.clear();
                format!("匹配 {count} 间房")
            };
        }
        if !term.is_empty() || field.has_focus() {
            egui::ScrollArea::vertical()
                .id_salt("rooms")
                .max_height(116.)
                .show(ui, |ui| {
                    for room in &r.catalog {
                        let caption = format!(
                            "{} {} {}",
                            room.room_num,
                            room.name.as_deref().unwrap_or(""),
                            room.refno
                        );
                        if !caption.to_lowercase().contains(&term) {
                            continue;
                        }
                        if let Some(id) = parse_id(&room.refno)
                            && ui
                                .selectable_label(q.rooms.contains(&id), caption)
                                .clicked()
                        {
                            if q.rooms.contains(&id) {
                                q.rooms.retain(|v| *v != id)
                            } else {
                                q.rooms.push(id)
                            }
                        }
                    }
                });
        }
        ui.horizontal_wrapped(|ui| {
            if button(ui, "添加所在房间") {
                if let RoomVm::Ready(data) = &vm.rooms
                    && vm.selection.primary() == Some(data.refno)
                {
                    for id in data.relations.iter().filter_map(|v| v.room) {
                        if !q.rooms.contains(&id) {
                            q.rooms.push(id)
                        }
                    }
                    self.message = format!("已选 {} 间房", q.rooms.len());
                } else {
                    self.message = "请选中构件，等待房间归属就绪".into()
                }
            }
            if button(ui, "刷新清单") {
                cmds.push(Cmd::RoomTree(RoomTreeAction::Refresh))
            }
            if !q.rooms.is_empty() && button(ui, "清空选房") {
                q.rooms.clear()
            }
            q.rooms.retain(|id| {
                let num = r
                    .catalog
                    .iter()
                    .find(|room| parse_id(&room.refno) == Some(*id))
                    .map(|room| room.room_num.as_str())
                    .unwrap_or("");
                !button(ui, &format!("{num} {id} ×"))
            });
        });
        if !self.message.is_empty() {
            ui.weak(&self.message);
        }
        ui.label("专业 · 留空查询全部");
        let opts = &r.data.page.filter_options;
        let mut specs: Vec<i64> = if opts.spec_values.is_empty() {
            (0..=6).collect()
        } else {
            opts.spec_values.iter().map(|v| v.value).collect()
        };
        specs.extend(&q.specs);
        specs.sort_unstable();
        specs.dedup();
        ui.horizontal_wrapped(|ui| {
            for n in specs {
                let label = spec_name(n);
                let selected = q.specs.contains(&n);
                let label = if let Some(opt) = opts.spec_values.iter().find(|f| f.value == n) {
                    format!("{label} {}", opt.count)
                } else {
                    label
                };
                if ui.selectable_label(selected, label).clicked() {
                    if selected {
                        q.specs.retain(|s| *s != n)
                    } else {
                        q.specs.push(n)
                    }
                }
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut q.nouns)
                .desired_width(f32::INFINITY)
                .hint_text("构件类型，例如 PIPE,EQUI,BRAN"),
        );
        ui.horizontal_wrapped(|ui| {
            for item in opts.nouns.iter().take(8) {
                let selected = q
                    .nouns
                    .split(',')
                    .any(|s| s.trim().eq_ignore_ascii_case(&item.value));
                if ui
                    .selectable_label(selected, format!("{} {}", item.value, item.count))
                    .clicked()
                {
                    let mut values: Vec<_> = q
                        .nouns
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&item.value))
                        .collect();
                    if !selected {
                        values.push(&item.value)
                    }
                    q.nouns = values.join(",");
                }
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut q.keyword)
                .desired_width(f32::INFINITY)
                .hint_text("关键词 · 构件编号或类型"),
        );
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut q.negative, "显示负实体");
            ui.checkbox(&mut q.loaded, "仅看已加载");
            ui.checkbox(&mut q.visible, "仅看当前可见");
        });
    }
    pub(super) fn show(&mut self, ui: &mut Ui, t: &Tokens, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
        let r = &vm.room_range;
        if self.generation != r.generation {
            *self = Self {
                generation: r.generation,
                ..Default::default()
            }
        }
        if let Some((seq, origin)) = &r.input
            && *seq != self.input
        {
            if let Some(prefill) = &r.prefill
                && self.input == 0
            {
                self.draft = prefill.clone();
            }
            self.input = *seq;
            self.all_results = false;
            self.copy_result = None;
            self.selected = None;
            match origin {
                Origin::Object(id, line) => {
                    self.id = id.to_string();
                    self.line = *line;
                    self.from_id = true;
                    self.draft.nearby = true;
                    self.draft.sort = Sort::Distance;
                }
                Origin::Point(p) => {
                    self.point = p.map(|v| v.to_string());
                    self.from_id = false;
                }
                Origin::Selected(id) => self.selected = Some(*id),
            }
            self.mini = false;
            self.compact = false;
        }
        if r.serial != self.applied {
            self.scope_key = None;
            self.all_results = false;
            self.copy_result = None;
        }
        if r.serial != self.applied && r.pending.is_none() && r.error.is_some() {
            self.applied = r.serial;
        }
        if r.serial != self.applied && r.pending.is_none() && r.error.is_none() {
            self.applied = r.serial;
            if let Some(saved) = &r.query
                && let Origin::Selected(id) = saved.origin
                && self.selected == Some(id)
                && let Some(center) = r.data.page.center
            {
                self.selected = None;
                self.point = center.mm().map(|c| c.to_string());
            }
            if self.expanded.is_empty() {
                if r.nodes.len() <= 5 {
                    self.expanded.extend(r.nodes.iter().map(|n| n.id.clone()))
                } else if let Some(n) = r.nodes.iter().max_by_key(|n| n.count) {
                    self.expanded.insert(n.id.clone());
                }
            }
        }
        egui::Frame::NONE.inner_margin(8.).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if button(
                    ui,
                    if self.mini {
                        "展开面板"
                    } else {
                        "收起面板"
                    },
                ) {
                    self.mini = !self.mini
                }
                if r.restore && button(ui, "恢复场景") {
                    dispatch(cmds, Action::Restore)
                }
                if (r.query.is_some() || r.error.is_some()) && button(ui, "清空") {
                    dispatch(cmds, Action::Clear);
                    self.expanded.clear();
                    self.compact = false;
                    self.search.clear();
                    self.empty = false;
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("spatial-panel")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if self.mini {
                        ui.label(&r.summary);
                        if r.pending.is_some() {
                            ui.spinner();
                        }
                        return;
                    }
                    if self.along.show(ui,vm,cmds,t) { return; }
                    if r.query.is_none() {
                        self.compact = false;
                    }
                    if r.query.is_some()
                        && button(
                            ui,
                            if self.compact {
                                "展开查询条件"
                            } else {
                                "收起查询条件"
                            },
                        )
                    {
                        self.compact = !self.compact;
                    }
                    if !r.records.is_empty()
                        || r.measuring.is_some()
                        || r.storage_error.is_some()
                        || r.measurement_error.is_some()
                    {
                        ui.collapsing(
                            format!("本机净距记录（{}）", r.records.len()),
                            |ui| records(ui, t, r, cmds),
                        );
                    }
                    if let Some(note) = &r.scene_note {
                        ui.colored_label(t.warn, note);
                    }
                    if let Some(e) = &r.measurement_error {
                        ui.colored_label(t.danger, e);
                    }
                    let mut execute = None;
                    let room_search_was_empty = self.rooms.is_empty();
                    let editing_before = ui.memory(|m| m.focused());
                    if !self.compact {
                        let before = self.query();
                        self.origin(ui, vm, cmds);
                        ui.collapsing("更多条件", |ui| self.filters(ui, vm, cmds));
                        let q = self.query();
                        if q != before {
                            self.all_results = false;
                            self.copy_result = None;
                        }
                        if let Err(msg) = &q {
                            ui.weak(msg);
                        }
                        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter))
                            && editing_before.is_some()
                            && ui.memory(|m| m.focused().is_none())
                            && room_search_was_empty
                            && self.rooms.is_empty();
                        let clicked = ui
                            .add_enabled(
                                q.is_ok(),
                                egui::Button::new(
                                    RichText::new("执行空间查询").color(t.accent_ink),
                                )
                                .fill(t.accent)
                                .min_size(egui::vec2(ui.available_width(), 29.)),
                            )
                            .clicked();
                        if (clicked || enter)
                            && let Ok(q) = &q
                        {
                            self.expanded.clear();
                            self.search.clear();
                            self.empty = false;
                            execute = Some(q.clone());
                        }
                    }
                    if let Some(q) = execute {
                        dispatch(cmds, Action::Submit(q));
                    }
                    let q = self.query();
                    if r.pending.is_some() {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(if r.completing {
                                "正在补齐明细…"
                            } else {
                                "正在查询…"
                            });
                            if button(ui, "取消") {
                                dispatch(cmds, Action::Cancel)
                            }
                        });
                    }
                    if let Some(msg) = &r.error {
                        ui.colored_label(t.danger, msg);
                    }
                    if let Some(saved) = &r.query {
                        ui.separator();
                        if !q.as_ref().is_ok_and(|v| {
                            let mut v = v.clone();
                            if let Origin::Selected(_) = saved.origin
                                && let Some(center) = r.data.page.center
                                && v.origin == Origin::Point(center.mm())
                            {
                                v.origin = saved.origin.clone();
                            }
                            v.page = saved.page;
                            v.list = saved.list;
                            v.show_rooms = saved.show_rooms;
                            v.sort = saved.sort;
                            v == *saved
                        }) {
                            ui.colored_label(t.warn, "条件已更改，当前仍为上次结果");
                        }
                        ui.strong(&r.summary);
                        let shape = if saved.cube {
                            "立方体 · 半边长"
                        } else {
                            "球形 · 半径"
                        };
                        ui.weak(format!("{shape} {} m", saved.metres));
                        if let Some(p) = r.data.page.center {
                            ui.weak(format!("中心 {:.1}, {:.1}, {:.1} mm", p.x, p.y, p.z));
                        }
                        if let Some(id) = saved.source() {
                            ui.weak(format!("源构件 {id}"));
                        }
                        if let Some(e) = &r.data.page.coverage {
                            ui.weak(if e == "global-tree" {
                                "覆盖范围 · 全局空间索引"
                            } else {
                                e
                            });
                        }
                        if matches!(saved.origin, Origin::Object(_, true)) {
                            ui.label("沿管道中心线查询");
                        }
                        let warnings = r.data.notes.iter().chain(&r.data.page.warnings);
                        for w in warnings {
                            ui.colored_label(t.warn, w);
                        }
                        if r.measuring.is_some() {
                            ui.spinner();
                            ui.label("正在精算表面净距…");
                        }
                        if let Some(id) = saved.source()
                            && let Some(item) = r
                                .records
                                .iter()
                                .rev()
                                .find(|item| item.current && parse_id(&item.source) == Some(id))
                        {
                            ui.label(format!(
                                "净距 {} · {:.2} mm",
                                item.target, item.value.distance_mm
                            ));
                        }
                        ui.add_enabled_ui(r.pending.is_none(), |ui| {
                            let mut next = saved.clone();
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .selectable_value(&mut next.list, false, "房间层级")
                                    .clicked()
                                    | ui.selectable_value(&mut next.list, true, "构件列表")
                                        .clicked()
                                {
                                    self.draft.list = next.list;
                                    next.page = 1;
                                }
                                if next.list && sort(ui, &mut next.sort) {
                                    self.draft.sort = next.sort;
                                    next.page = 1;
                                }
                            });
                            if &next != saved {
                                dispatch(cmds, Action::Change(next))
                            }
                            if saved.list {
                                self.list(ui, r, saved, cmds)
                            } else {
                                self.tree(ui, t, r, saved, cmds)
                            }
                        });
                    }
                });
        });
    }
    fn list(&mut self, ui: &mut Ui, r: &Results, q: &Query, cmds: &mut Vec<Cmd>) {
        let page = &r.data.page;
        let ids: Vec<_> = page
            .results
            .iter()
            .filter_map(|i| parse_id(&i.refno))
            .collect();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(q.page > 1, egui::Button::new("上一页"))
                .clicked()
            {
                let mut n = q.clone();
                n.page -= 1;
                dispatch(cmds, Action::Change(n))
            }
            ui.label(format!(
                "{}/{} 页",
                q.page,
                page.total_count.div_ceil(q.size).max(1)
            ));
            if ui
                .add_enabled(page.has_more, egui::Button::new("下一页"))
                .clicked()
            {
                let mut n = q.clone();
                n.page += 1;
                dispatch(cmds, Action::Change(n))
            }
            copy_button(ui, "本页", &ids, &mut self.copy_result);
            copy_button(
                ui,
                if r.data.ids.truncated_results {
                    "已取得"
                } else {
                    "全部"
                },
                &r.data.all,
                &mut self.copy_result,
            );
        });
        copy_status(ui, &mut self.copy_result);
        ui.horizontal_wrapped(|ui| {
            let mut next = q.clone();
            if ui.checkbox(&mut next.show_rooms, "本页所在房间").changed() {
                dispatch(cmds, Action::Change(next));
            }
            if q.show_rooms {
                for (id, name, n) in &r.data.room_names {
                    if button(ui, &format!("{name} · {n}")) {
                        dispatch(cmds, Action::Room(*id));
                    }
                }
            }
        });
        toolbar(ui, r, &ids, &r.data.all, cmds);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.by_db, false, "按专业");
            ui.selectable_value(&mut self.by_db, true, "按库");
        });
        let buckets = if self.by_db {
            &r.data.ids.by_dbnum
        } else {
            &r.data.ids.by_spec_value
        };
        let mut groups = BTreeMap::new();
        for item in &page.results {
            let key = if self.by_db {
                item.dbnum.to_string()
            } else {
                item.spec_value.to_string()
            };
            groups.entry(key).or_insert_with(Vec::new).push(item);
        }
        for (k, refs) in buckets {
            if !refs.is_empty() {
                groups.entry(k.clone()).or_default();
            }
        }
        ui.collapsing("分组操作", |ui| {
            for (k, items) in groups {
                let group = buckets.get(&k);
                let count = group.map_or(items.len(), Vec::len);
                if count == 0 {
                    continue;
                }
                ui.horizontal_wrapped(|ui| {
                    let name = if self.by_db {
                        format!("库 {k}")
                    } else {
                        spec_name(k.parse().unwrap_or(0))
                    };
                    let scope = if group.is_some() { "全部" } else { "本页" };
                    ui.label(format!("{name} · {scope} {count} 项"));
                    actions(ui, cmds, || match group {
                        Some(ids) => ids.iter().filter_map(|s| parse_id(s)).collect(),
                        None => items.iter().filter_map(|i| parse_id(&i.refno)).collect(),
                    });
                });
            }
        });
        if ids.is_empty() {
            ui.weak("本页没有符合条件的构件");
        }
        for item in &page.results {
            let Some(id) = parse_id(&item.refno) else {
                continue;
            };
            ui.push_id(id, |ui| {
                ui.horizontal_wrapped(|ui| {
                    eye(ui, r, id, cmds);
                    if ui
                        .selectable_label(false, format!("{}  {}", item.noun, id))
                        .on_hover_text("加载并定位")
                        .clicked()
                    {
                        scene(cmds, Op::Locate, vec![id], Some(item.aabb))
                    }
                    ui.label(format_distance(item.distance));
                    if let Some(source) = q.source()
                        && source != id
                        && ui
                            .add_enabled(
                                r.measuring.is_none(),
                                egui::Button::new("净距标注").small(),
                            )
                            .clicked()
                    {
                        dispatch(cmds, Action::Measure(source, id))
                    }
                });
                if let Some(rooms) = r.data.memberships.get(&id) {
                    ui.weak(rooms.join("、"));
                }
                ui.weak(format!(
                    "{} · {} · 库 {}",
                    item.name.as_deref().unwrap_or("无名称"),
                    spec_name(item.spec_value),
                    item.dbnum
                ));
            });
        }
    }
    fn tree(&mut self, ui: &mut Ui, t: &Tokens, r: &Results, q: &Query, cmds: &mut Vec<Cmd>) {
        let Some(tree) = &r.data.tree else { return };
        if q.intersections {
            let warning = match tree.room_intersections.as_deref() {
                Some("complete") => None,
                Some("partial") => Some("部分房间无法判断"),
                Some("unavailable") => Some("房间相交检测不可用"),
                _ => Some("服务未返回相交检测状态"),
            };
            if let Some(w) = warning {
                ui.colored_label(t.warn, w);
            }
            ui.checkbox(&mut self.empty, "仅看相交且未命中构件的房间");
        } else {
            self.empty = false;
        }
        if tree.tubes_truncated {
            ui.colored_label(t.warn, "直管结果已截断，请缩小范围");
        }
        for w in &tree.warnings {
            ui.colored_label(t.warn, w);
        }
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .desired_width(f32::INFINITY)
                .hint_text("查找房间号、名称或编号"),
        );
        if search.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.search.clear()
        }
        if self.scope_key.as_ref().is_none_or(|(rev, term, empty)| {
            *rev != r.revision || *term != self.search || *empty != self.empty
        }) {
            self.scope_key = Some((r.revision, self.search.clone(), self.empty));
            self.all_results = false;
            self.copy_result = None;
            let term = self
                .search
                .trim()
                .trim_start_matches('=')
                .replace('/', "_")
                .to_lowercase();
            let searching = !self.search.trim().is_empty();
            self.matches = r
                .nodes
                .iter()
                .enumerate()
                .filter_map(|(i, n)| {
                    ((!self.empty || n.meta == "仅范围相交")
                        && (!searching || !term.is_empty())
                        && n.hover.to_lowercase().contains(&term))
                    .then_some(i)
                })
                .collect();
            self.filtered = (!self.empty && (searching || self.matches.is_empty()))
                .then(|| BulkScope::filtered(self.matches.iter().map(|&i| &r.nodes[i])));
        }
        ui.horizontal_wrapped(|ui| {
            if button(ui, "展开房间") {
                self.expanded
                    .extend(self.matches.iter().map(|&i| r.nodes[i].id.clone()));
            }
            if button(ui, "收起房间") {
                self.expanded.clear();
            }
            ui.label(format!("当前 {} 组", self.matches.len()));
        });
        if !self.empty {
            let truncated = r.data.ids.truncated_results;
            let all_name = if truncated {
                "已取得"
            } else {
                "全部结果"
            };
            if let Some(filtered) = &self.filtered {
                ui.horizontal_wrapped(|ui| {
                    let label = if filtered.missing {
                        "当前筛选 · 待补齐".into()
                    } else {
                        format!("当前筛选 {}", filtered.components.len())
                    };
                    if ui
                        .selectable_value(&mut self.all_results, false, label)
                        .changed()
                        | ui.selectable_value(
                            &mut self.all_results,
                            true,
                            format!("{all_name} {}", r.data.all.len()),
                        )
                        .changed()
                    {
                        self.copy_result = None;
                    }
                });
            }
            let current = self.filtered.as_ref().filter(|_| !self.all_results);
            if current.is_some_and(|scope| scope.missing) {
                ui.label("当前房间明细不完整，补齐后可操作");
                if button(ui, "补齐明细") {
                    dispatch(cmds, Action::Complete);
                }
            } else {
                let (components, models, title) = match current {
                    Some(scope) => (
                        scope.components.as_slice(),
                        scope.models.as_slice(),
                        "筛选结果",
                    ),
                    None => (r.data.all.as_slice(), r.scene_ids.as_slice(), all_name),
                };
                let roots = models.len().saturating_sub(components.len());
                if roots > 0 {
                    ui.label(format!("场景操作另含 {roots} 个管道分支"));
                }
                toolbar(ui, r, models, models, cmds);
                copy_button(ui, title, components, &mut self.copy_result);
            }
            copy_status(ui, &mut self.copy_result);
        }
        if self.matches.is_empty() {
            ui.label("没有符合当前条件的结果");
        }
        for &i in &self.matches {
            let n = &r.nodes[i];
            row(ui, r, n, 0, &mut self.expanded, cmds)
        }
    }
}
fn sort(ui: &mut Ui, sort: &mut Sort) -> bool {
    let before = *sort;
    for (s, l) in [
        (Sort::Distance, "距离"),
        (Sort::Spec, "专业优先"),
        (Sort::Name, "名称"),
    ] {
        ui.selectable_value(sort, s, l);
    }
    before != *sort
}
fn eye(ui: &mut Ui, r: &Results, id: RefU64, cmds: &mut Vec<Cmd>) {
    let state = r.scene.models.get(&id);
    if button(
        ui,
        match state {
            Some(true) => "隐藏",
            Some(false) => "显示",
            None => "未加载",
        },
    ) {
        scene(
            cmds,
            if state == Some(&true) {
                Op::Hide
            } else {
                Op::Show
            },
            vec![id],
            None,
        )
    }
}
fn actions(ui: &mut Ui, cmds: &mut Vec<Cmd>, ids: impl Fn() -> Vec<RefU64>) {
    ui.menu_button("操作", |ui| {
        for (op, label) in [
            (Op::Load, "加载"),
            (Op::Only, "仅显示"),
            (Op::Isolate, "隔离"),
            (Op::Show, "显示"),
            (Op::Hide, "隐藏"),
        ] {
            if ui.button(label).clicked() {
                scene(cmds, op, ids(), None);
                ui.close()
            }
        }
    });
}
fn toolbar(ui: &mut Ui, r: &Results, load: &[RefU64], all: &[RefU64], cmds: &mut Vec<Cmd>) {
    let list = r.query.as_ref().is_some_and(|q| q.list);
    let extra = r.query.as_ref().and_then(|q| match q.origin {
        Origin::Object(id, true) if !all.is_empty() && !all.contains(&id) => Some(id),
        _ => None,
    });
    if extra.is_some() {
        ui.label("仅显示及隔离另含源分支");
    }
    ui.horizontal_wrapped(|ui| {
        let count = load
            .iter()
            .filter(|id| !r.scene.models.contains_key(*id))
            .count();
        if ui
            .add_enabled(
                count > 0,
                egui::Button::new(format!(
                    "{} {count}",
                    if r.query.as_ref().is_some_and(|v| v.list) {
                        "加载本页剩余"
                    } else {
                        "加载剩余模型"
                    }
                ))
                .small(),
            )
            .clicked()
        {
            scene(
                cmds,
                Op::Load,
                load.iter()
                    .filter(|id| !r.scene.models.contains_key(*id))
                    .copied()
                    .collect(),
                None,
            )
        }
        for (op, label) in [
            (Op::Show, "显示"),
            (Op::Hide, "隐藏"),
            (Op::Only, "仅显示"),
            (Op::Isolate, "隔离"),
        ] {
            let count =
                all.len() + usize::from(extra.is_some() && matches!(op, Op::Only | Op::Isolate));
            let scope = if list && r.data.ids.truncated_results {
                "已取得"
            } else if list {
                "全部"
            } else {
                ""
            };
            if ui
                .add_enabled(
                    count > 0,
                    egui::Button::new(format!("{label}{scope} {count}")).small(),
                )
                .clicked()
            {
                scene(cmds, op, all.to_vec(), None)
            }
        }
    });
}
fn row(
    ui: &mut Ui,
    r: &Results,
    n: &RoomTreeNode,
    depth: usize,
    expanded: &mut HashSet<RoomNodeId>,
    cmds: &mut Vec<Cmd>,
) {
    let can_expand = !n.children.is_empty() || (!n.leaves_inline && n.leaf_selector.is_some());
    let open = expanded.contains(&n.id);
    ui.push_id(&n.id, |ui| {
        let mut toggle = false;
        ui.horizontal_wrapped(|ui| {
            ui.add_space(7. * depth as f32);
            if can_expand && button(ui, if open { "−" } else { "+" }) {
                toggle = true
            }
            if n.kind() == RoomNodeKind::Element
                && let Some(id) = n.refno
            {
                eye(ui, r, id, cmds)
            }
            if let Some((b, s)) = n.id.tube_segment() {
                let visible = r.scene.tubes.get(&b).and_then(|v| v.get(&s));
                if button(
                    ui,
                    if visible == Some(&true) {
                        "隐藏"
                    } else {
                        "显示"
                    },
                ) {
                    dispatch(cmds, Action::Tube(b, s, visible != Some(&true)))
                }
            }
            let label = ui
                .selectable_label(false, format!("{}  {}", n.label, n.meta))
                .on_hover_text(&n.hover);
            if label.clicked() {
                if let Some(tube) = &n.tube {
                    dispatch(cmds, Action::Room(tube.unit));
                    cmds.push(Cmd::Model(crate::ModelAction::FocusBounds {
                        min_mm: tube.aabb.min.map(|v| v as f32),
                        max_mm: tube.aabb.max.map(|v| v as f32),
                    }))
                } else if n.kind() == RoomNodeKind::Element
                    && let Some(id) = n.refno
                {
                    scene(cmds, Op::Locate, vec![id], None)
                } else if let Some(id) = n.refno {
                    dispatch(cmds, Action::Room(id))
                } else {
                    toggle = true
                }
            }
            if n.kind() == RoomNodeKind::Room
                && let Some(id) = n.refno
                && button(ui, "显示房间")
            {
                scene(cmds, Op::Load, vec![id], None);
            }
            if n.kind() == RoomNodeKind::Element
                && let Some(target) = n.refno
                && let Some(source) = r.query.as_ref().and_then(Query::source)
                && source != target
                && ui
                    .add_enabled(r.measuring.is_none(), egui::Button::new("净距标注").small())
                    .clicked()
            {
                dispatch(cmds, Action::Measure(source, target));
            }
            if !n.leaves_inline
                && let Some(only) = &n.leaf_selector
            {
                if r.expanding.as_ref() == Some(only) {
                    ui.spinner();
                } else if let Some((sel, reason)) = &r.detail_error
                    && sel == only
                {
                    if ui.small_button("重试明细").on_hover_text(reason).clicked() {
                        toggle = true;
                    }
                } else if button(ui, "展开明细") {
                    toggle = true;
                }
            }
            if can_expand && n.leaves_inline {
                actions(ui, cmds, || {
                    let mut ids = refnos_under(n);
                    ids.extend(bran_units_under(n));
                    ids
                })
            }
            if let Some(count) = n.shared_rooms {
                ui.weak(format!("跨 {count} 房"));
            }
            if n.tube.is_some() && !n.tags.is_empty() {
                for tag in &n.tags {
                    ui.weak(&tag.text);
                }
            }
        });
        if toggle {
            if !n.leaves_inline
                && let Some(selector) = &n.leaf_selector
            {
                dispatch(cmds, Action::Expand(selector.clone()));
                expanded.insert(n.id.clone());
            } else if open {
                expanded.remove(&n.id);
            } else {
                expanded.insert(n.id.clone());
            }
        }
        if expanded.contains(&n.id) {
            for child in &n.children {
                row(ui, r, child, depth + 1, expanded, cmds)
            }
        }
    });
}
fn records(ui: &mut Ui, t: &Tokens, r: &Results, cmds: &mut Vec<Cmd>) {
    if let Some(e) = &r.storage_error {
        ui.colored_label(t.warn, e);
        if button(ui, "重试") {
            dispatch(cmds, Action::Save)
        }
    }
    for (i, item) in r.records.iter().enumerate() {
        let (Some(a), Some(b)) = (parse_id(&item.source), parse_id(&item.target)) else {
            continue;
        };
        ui.push_id(i, |ui| {
            ui.label(format!("{a} → {b} · {:.2} mm", item.value.distance_mm));
            if !item.hidden && item.follows_hidden_model(&r.scene) {
                ui.weak("标注随构件隐藏，显示构件后恢复");
            }
            if !item.current {
                ui.colored_label(t.warn, "历史值，请重算");
            }
            ui.horizontal_wrapped(|ui| {
                if button(ui, "定位") {
                    scene(cmds, Op::Locate, vec![a, b], None)
                }
                if ui
                    .add_enabled(r.measuring.is_none(), egui::Button::new("重算").small())
                    .clicked()
                {
                    dispatch(cmds, Action::Measure(a, b))
                }
                if button(ui, if item.hidden { "显示" } else { "隐藏" }) {
                    dispatch(cmds, Action::Toggle(i))
                }
                if button(ui, "删除") {
                    dispatch(cmds, Action::Remove(i))
                }
            });
        });
    }
}
pub(super) fn confirm(ctx: &egui::Context, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    let Some(targets) = &vm.room_range.confirm else {
        return;
    };
    egui::Modal::new(egui::Id::unique("spatial-confirm")).show(ctx, |ui| {
        ui.heading("确认批量操作");
        let verb = match targets.op {
            Op::Hide => "隐藏",
            Op::Only => "仅显示",
            Op::Isolate => "隔离",
            Op::Load => "加载",
            Op::Show => "显示",
            Op::Locate => "定位",
        };
        ui.label(format!("即将{verb} {} 个模型。", targets.ids.len()));
        ui.horizontal(|ui| {
            if ui.button("取消").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                dispatch(cmds, Action::Confirm(false))
            }
            if ui.button("继续").clicked() {
                dispatch(cmds, Action::Confirm(true))
            }
        });
    });
}
