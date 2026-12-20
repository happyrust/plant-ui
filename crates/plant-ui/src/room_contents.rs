//! 房间明细。使用与房间树相同的专业和交付单元，非单元构件按类型展开。
use super::*;
use crate::style::room_controls as ctrl;
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub id: RefU64,
    pub noun: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Unit {
    pub id: Option<RefU64>,
    pub noun: String,
    pub name: String,
    pub spec: Option<i64>,
    pub members: Vec<Member>,
}
impl Unit {
    pub fn discipline(&self) -> String {
        self.spec
            .map(crate::room_tree::spec_name)
            .unwrap_or_else(|| "未知或其他".to_owned())
    }
    pub fn category(&self) -> &'static str {
        if self.id.is_some() {
            "最小交付单元"
        } else {
            "非最小交付单元"
        }
    }
    pub fn label(&self) -> String {
        match self.id {
            Some(id) if self.name.is_empty() => id.to_e3d_id(),
            Some(_) => self.name.clone(),
            None => self.noun.clone(),
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attribution {
    pub automatic: String,
    pub manual: String,
    pub effective: String,
    pub primary: String,
    pub status: String,
}
impl Attribution {
    pub fn manual(&self) -> bool {
        self.status != "自动计算"
    }
    pub fn pending(&self) -> bool {
        matches!(self.status.as_str(), "待复核" | "目标失效")
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contents {
    pub attribution: BTreeMap<RefU64, Attribution>,
    pub moved_in: usize,
    pub moved_out: usize,
    pub pending: usize,
    pub revision: Option<String>,
    pub units: Vec<Unit>,
}
impl Contents {
    pub fn members(&self) -> usize {
        self.units.iter().map(|u| u.members.len()).sum()
    }
    pub fn unit_count(&self) -> usize {
        self.units
            .iter()
            .filter_map(|u| u.id)
            .collect::<HashSet<_>>()
            .len()
    }
    pub fn unassigned(&self) -> usize {
        self.units
            .iter()
            .filter(|u| u.id.is_none())
            .map(|u| u.members.len())
            .sum()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Node {
    Spec(Option<i64>),
    Category(Option<i64>, bool),
    Group(usize),
    Leaf(usize, usize),
}
#[derive(Default)]
pub(super) struct Inspector {
    room: Option<RefU64>,
    data: Option<Result<Arc<Contents>, String>>,
    query: String,
    folded: HashSet<Node>,
    expanded: HashSet<usize>,
    reset_scroll: bool,
    checked: HashSet<RefU64>,
    source: usize,
}
impl State {
    pub fn is_exporting(&self) -> bool {
        self.exporting
    }
    pub fn receive_contents(&mut self, room: RefU64, value: Result<Arc<Contents>, String>) {
        if self.inspector.room == Some(room) {
            if let Ok(data) = &value {
                self.inspector.folded = data
                    .units
                    .iter()
                    .map(|unit| Node::Category(unit.spec, unit.id.is_some()))
                    .collect();
            }
            self.inspector.data = Some(value);
            self.inspector.reset_scroll = true;
        }
    }
    pub fn reset_contents(&mut self) {
        self.inspector = Inspector::default();
    }
    pub fn export_progress(&mut self, msg: String) {
        self.export_message = Some(msg);
    }
    pub(super) fn enter(&mut self, row: &Row, cmds: &mut Vec<Cmd>) {
        self.selected = Some(row.room);
        self.inspector = Inspector {
            room: Some(row.room),
            ..Default::default()
        };
        if !self.exporting {
            self.export_message = None;
        }
        if row.panel_count == 0 || !row.valid_name {
            self.inspector.data = Some(Ok(Arc::default()));
        } else {
            cmds.push(Cmd::InspectRoom(row.clone()));
        }
    }
    pub(super) fn leave(&mut self) {
        self.reset_contents();
        self.scroll = true;
        self.first = true;
    }
}
struct Line {
    node: Node,
    count: usize,
    groups: usize,
}
impl Inspector {
    fn admits(&self, data: &Contents, id: RefU64) -> bool {
        let a = data.attribution.get(&id);
        match self.source {
            1 => a.is_none_or(|v| !v.manual()),
            2 => a.is_some_and(Attribution::manual),
            3 => a.is_some_and(Attribution::pending),
            _ => true,
        }
    }
    fn matching(&self, data: &Contents, node: Option<Node>) -> Vec<RefU64> {
        let q = self.query.trim().to_lowercase();
        let matches = |s: &str| s.to_lowercase().contains(&q);
        let mut ids = Vec::new();
        if let Some(Node::Leaf(i, j)) = node {
            return vec![data.units[i].members[j].id];
        }
        for (i, u) in data.units.iter().enumerate() {
            let use_group = match node {
                None => true,
                Some(Node::Spec(spec)) => spec == u.spec,
                Some(Node::Category(spec, unit)) => spec == u.spec && unit == u.id.is_some(),
                Some(Node::Group(n)) => i == n,
                _ => false,
            };
            if !use_group {
                continue;
            }
            let all = q.is_empty()
                || matches(&u.discipline())
                || matches(&u.noun)
                || matches(&u.name)
                || u.id
                    .is_some_and(|id| matches(&id.to_e3d_id()) || matches(&id.to_string()));
            ids.extend(
                u.members
                    .iter()
                    .filter(|m| {
                        self.admits(data, m.id)
                            && (all
                                || matches(&m.noun)
                                || matches(&m.name)
                                || matches(&m.id.to_e3d_id())
                                || matches(&m.id.to_string()))
                    })
                    .map(|m| m.id),
            );
        }
        ids
    }
}
impl Inspector {
    pub(super) fn current(&self) -> Option<RefU64> {
        self.room
    }
    fn lines(&self, data: &Contents) -> Vec<Line> {
        let mut out = Vec::new();
        let q = self.query.trim().to_lowercase();
        let matches = |s: &str| s.to_lowercase().contains(&q);
        let mut specs = BTreeMap::<Option<i64>, [Vec<usize>; 2]>::new();
        for (i, u) in data.units.iter().enumerate() {
            specs.entry(u.spec).or_default()[usize::from(u.id.is_none())].push(i);
        }
        let mut sections: Vec<_> = specs.into_iter().collect();
        sections.sort_by_key(|(v, _)| (v.unwrap_or(0) == 0, *v));
        for (spec, categories) in sections {
            let spec_node = Node::Spec(spec);
            let start = out.len();
            out.push(Line {
                node: spec_node,
                count: 0,
                groups: 0,
            });
            let mut sum = 0;
            for (index, units) in categories.into_iter().enumerate() {
                let cat = Node::Category(spec, index == 0);
                let pos = out.len();
                out.push(Line {
                    node: cat,
                    count: 0,
                    groups: 0,
                });
                let mut groups = 0;
                let mut count = 0;
                for i in units {
                    let u = &data.units[i];
                    let all = q.is_empty()
                        || matches(&u.discipline())
                        || matches(&u.noun)
                        || matches(&u.name)
                        || u.id
                            .is_some_and(|id| matches(&id.to_e3d_id()) || matches(&id.to_string()));
                    let here = out.len();
                    out.push(Line {
                        node: Node::Group(i),
                        count: 0,
                        groups: 0,
                    });
                    let mut hits = 0;
                    let open = self.open(Node::Group(i));
                    if all && !open && self.source == 0 {
                        hits = u.members.len();
                    } else {
                        for (j, m) in u.members.iter().enumerate() {
                            if !self.admits(data, m.id) {
                                continue;
                            }
                            if all
                                || matches(&m.noun)
                                || matches(&m.name)
                                || matches(&m.id.to_e3d_id())
                                || matches(&m.id.to_string())
                            {
                                hits += 1;
                                if open {
                                    out.push(Line {
                                        node: Node::Leaf(i, j),
                                        count: 1,
                                        groups: 0,
                                    });
                                }
                            }
                        }
                    }
                    if hits == 0 {
                        out.truncate(here);
                    } else {
                        out[here].count = hits;
                        count += hits;
                        groups += 1;
                    }
                }
                if groups == 0 {
                    out.truncate(pos);
                } else {
                    if self.folded.contains(&cat) {
                        out.truncate(pos + 1);
                    }
                    out[pos].count = count;
                    out[pos].groups = groups;
                    sum += count;
                }
            }
            if sum == 0 {
                out.truncate(start);
            } else {
                if self.folded.contains(&spec_node) {
                    out.truncate(start + 1);
                }
                out[start].count = sum;
            }
        }
        out
    }
    fn open(&self, node: Node) -> bool {
        match node {
            Node::Group(i) => {
                self.expanded.contains(&i)
                    || (!self.query.trim().is_empty() && !self.folded.contains(&node))
            }
            _ => !self.folded.contains(&node),
        }
    }
    fn toggle(&mut self, node: Node) {
        let open = self.open(node);
        if let Node::Group(i) = node {
            if open {
                self.expanded.remove(&i);
            } else {
                self.expanded.insert(i);
            }
        }
        if open {
            self.folded.insert(node);
        } else {
            self.folded.remove(&node);
        }
    }
}

pub(super) fn details(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    row: &Row,
    list: &List,
    state: &mut State,
    cmds: &mut Vec<Cmd>,
) {
    let width = ui.available_width();
    let small = width < d.px(620.);
    let tiny = width < d.px(420.);
    let pad = d.px(if small { 9. } else { 16. });
    let bar = block(ui, d.px(46.)).shrink2(vec2(pad, d.px(7.)));
    let back = span(bar, 0., d.px(if tiny { 65. } else { 105. }));
    if button(
        ui,
        back,
        t,
        d,
        if tiny {
            "‹ 返回"
        } else {
            "‹ 房间列表"
        },
        false,
        true,
    )
    .clicked()
    {
        state.leave();
        return;
    }
    let export_width = d.px(if small { 112. } else { 150. });
    let export = span(bar, bar.width() - export_width, export_width);
    let valid = matches!(&state.inspector.data,Some(Ok(c)) if row.member_count.is_none_or(|n|n==c.members()))
        && !list.legacy
        && !list.degraded
        && !list.counting
        && list.error.is_none()
        && !state.exporting;
    if button(
        ui,
        export,
        t,
        d,
        if state.exporting {
            "正在导出…"
        } else if small {
            "导出本房"
        } else {
            "导出本房明细"
        },
        true,
        valid,
    )
    .on_hover_text("导出本房全部专业、单元和构件，不受展开状态与明细搜索限制")
    .clicked()
    {
        state.exporting = true;
        state.export_message = None;
        cmds.push(Cmd::ExportRooms(vec![row.clone()]));
    }
    let title = span(
        bar,
        back.width() + d.px(9.),
        bar.width() - back.width() - export_width - d.px(14.),
    );
    let name = if small {
        row.number().to_string()
    } else {
        format!("{}   {}   ·   {}", row.number(), row.name, row.site_label())
    };
    paint(
        ui,
        title,
        Align2::LEFT_CENTER,
        name,
        Font::title(d),
        t.text_primary,
    );
    ui.interact(title, ui.scope_id().with("detail-title"), Sense::hover())
        .on_hover_text(format!(
            "{}   {}\n{}",
            row.name,
            row.room.to_e3d_id(),
            row.site_label()
        ));
    if let Some(msg) = list.error.as_ref().or(state.export_message.as_ref()) {
        let rect = block(ui, d.px(24.)).shrink2(vec2(pad, 0.));
        paint(
            ui,
            rect,
            Align2::LEFT_CENTER,
            msg,
            Font::meta(d),
            t.text_primary,
        );
        ui.interact(rect, ui.scope_id().with("report-result"), Sense::hover())
            .on_hover_text(msg);
    }
    let data = match state.inspector.data.clone() {
        None => {
            notice(ui, t, d, "正在读取最小交付单元和构件…", None, false, cmds);
            return;
        }
        Some(Err(e)) => {
            let line = block(ui, d.px(50.)).shrink2(vec2(pad, 0.));
            paint(
                ui,
                line,
                Align2::LEFT_CENTER,
                &e,
                Font::label(d),
                t.text_primary,
            );
            let retry = block(ui, d.px(36.)).shrink2(vec2(pad, 0.));
            if button(
                ui,
                span(retry, 0., d.px(142.)),
                t,
                d,
                "重新读取明细",
                false,
                true,
            )
            .clicked()
            {
                state.enter(row, cmds);
            }
            ui.allocate_space(ui.available_size());
            return;
        }
        Some(Ok(v)) => v,
    };
    if data.members() == 0 {
        let msg = if !row.valid_name {
            "房间命名不合规，无法读取归属"
        } else if row.panel_count == 0 {
            "没有边界面板，暂无构件明细"
        } else {
            "该房间暂无归属构件"
        };
        notice(
            ui,
            t,
            d,
            msg,
            Some("返回房间列表可选择其他房间。"),
            false,
            cmds,
        );
        return;
    }
    let status = block(ui, d.px(31.)).shrink2(vec2(pad, 0.));
    let stats = if small {
        format!(
            "单元 {}   ·   构件 {}   ·   非单元构件 {}",
            data.unit_count(),
            data.members(),
            data.unassigned()
        )
    } else {
        format!(
            "{} 个最小交付单元   ·   {} 个构件   ·   {} 个非单元构件",
            data.unit_count(),
            data.members(),
            data.unassigned()
        )
    };
    paint(
        ui,
        status,
        Align2::LEFT_CENTER,
        &stats,
        Font::meta(d),
        t.text_secondary,
    );
    ui.interact(status, ui.scope_id().with("stats"), Sense::hover())
        .on_hover_text(&stats);
    let s = &mut state.inspector;
    let boxline = block(ui, d.px(44.)).shrink2(vec2(pad, d.px(6.)));
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(boxline)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    bar.spacing_mut().item_spacing.x = d.px(7.);
    let field_width = (boxline.width() - d.px(if small { 95. } else { 355. })).max(d.px(64.));
    let search = egui::TextEdit::singleline(&mut s.query)
        .hint_text(if small {
            "专业、类型或参考号"
        } else {
            "搜索专业、最小交付单元、类型或参考号"
        })
        .desired_width(field_width)
        .min_size(vec2(0., d.input_h()));
    if bar.add(search).changed() {
        s.checked.clear();
        s.folded.clear();
        s.reset_scroll = true;
    }
    if !small {
        if ctrl::button(&mut bar, t, d, "聚焦房间", "", false, true).clicked() {
            cmds.push(Cmd::FocusRoom(row.room));
            state.open = false;
        }
        if list.service && ctrl::button(&mut bar, t, d, "在房间树中查看", "", false, true).clicked()
        {
            cmds.push(Cmd::RevealRoomInTree(row.room));
            state.open = false;
        }
    }
    bar.menu_button("视图 ▾", |ui| {
        if ui.button("展开全部").clicked() {
            s.folded.clear();
            s.expanded.extend(0..data.units.len());
            s.reset_scroll = true;
            ui.close();
        }
        if ui.button("收起到专业").clicked() {
            s.expanded.clear();
            s.folded = data.units.iter().map(|u| Node::Spec(u.spec)).collect();
            s.reset_scroll = true;
            ui.close();
        }
        if ui.button("重置筛选和展开状态").clicked() {
            s.query.clear();
            s.source = 0;
            s.checked.clear();
            s.folded = data
                .units
                .iter()
                .map(|u| Node::Category(u.spec, u.id.is_some()))
                .collect();
            s.expanded.clear();
            s.reset_scroll = true;
            ui.close();
        }
        if small {
            if ui.button("聚焦房间").clicked() {
                cmds.push(Cmd::FocusRoom(row.room));
                state.open = false;
                ui.close();
            }
            if list.service && ui.button("在房间树中查看").clicked() {
                cmds.push(Cmd::RevealRoomInTree(row.room));
                state.open = false;
                ui.close();
            }
        }
    });
    let selectable = list.service && !list.legacy && data.revision.is_some();
    if selectable {
        let tight = width < d.px(550.);
        let strip = block(ui, d.px(if tight { 76. } else { 43. })).shrink2(vec2(pad, d.px(4.)));
        let mut tools = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(strip)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        tools.spacing_mut().item_spacing = vec2(d.px(10.), d.px(5.));
        let primary = |ui: &mut Ui, s: &mut Inspector, cmds: &mut Vec<Cmd>| {
            if ctrl::button(
                ui,
                t,
                d,
                &format!("批量调整 ({})", s.checked.len()),
                "",
                true,
                !s.checked.is_empty() && !state.exporting && list.error.is_none() && !list.counting,
            )
            .clicked()
            {
                let mut ids: Vec<_> = s.checked.iter().copied().collect();
                ids.sort_unstable();
                cmds.push(Cmd::EditRoomAssignments(ids, Some(row.room)));
            }
        };
        tools.horizontal(|ui| {
            ui.set_height(d.btn_h());
            let filters = ["全部归属", "自动计算", "人工指定", "待复核或失效"];
            egui::ComboBox::from_id_salt("room-attribution")
                .width(d.px(125.))
                .selected_text(filters[s.source])
                .show_ui(ui, |ui| {
                    for (i, name) in filters.iter().enumerate() {
                        if ui.selectable_value(&mut s.source, i, *name).changed() {
                            s.checked.clear();
                            s.folded.clear();
                            s.reset_scroll = true;
                        }
                    }
                });
            if ctrl::link(
                ui,
                t,
                d,
                if tight { "全选" } else { "选中匹配项" },
                ph::CHECK_SQUARE,
            )
            .clicked()
            {
                s.checked = s.matching(&data, None).into_iter().collect();
            }
            if !s.checked.is_empty() && ui.button("清空").clicked() {
                s.checked.clear();
            }
            if !tight {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    primary(ui, s, cmds);
                    if ctrl::link(ui, t, d, "纠正记录", ph::CLOCK_COUNTER_CLOCKWISE).clicked() {
                        cmds.push(Cmd::RoomAssignmentHistory);
                    }
                });
            }
        });
        if tight {
            tools.horizontal(|ui| {
                if ctrl::link(ui, t, d, "纠正记录", ph::CLOCK_COUNTER_CLOCKWISE).clicked() {
                    cmds.push(Cmd::RoomAssignmentHistory);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    primary(ui, s, cmds)
                });
            });
        }
    } else {
        let info = block(ui, d.px(28.)).shrink2(vec2(pad, 0.));
        paint(
            ui,
            info,
            Align2::LEFT_CENTER,
            "当前服务仅显示自动计算结果",
            Font::meta(d),
            t.text_secondary,
        );
    }
    let lines = s.lines(&data);
    let head = block(ui, d.px(31.));
    ui.painter().rect_filled(head, 0, t.bg_header);
    let rr = head.shrink2(vec2(pad, 0.));
    paint(
        ui,
        rr,
        Align2::LEFT_CENTER,
        "专业 / 归类 / 单元或构件",
        Font::meta(d),
        t.text_secondary,
    );
    if !small {
        paint(
            ui,
            span(rr, rr.width() * 0.51, rr.width() * 0.30),
            Align2::LEFT_CENTER,
            "类型与参考号",
            Font::meta(d),
            t.text_secondary,
        );
    }
    paint(
        ui,
        rr,
        Align2::RIGHT_CENTER,
        "构件数 / 定位",
        Font::meta(d),
        t.text_secondary,
    );
    if lines.is_empty() {
        notice(
            ui,
            t,
            d,
            "没有匹配的单元或构件",
            Some("请修改搜索条件或点击重置。"),
            false,
            cmds,
        );
        return;
    }
    let area = ui.available_rect_before_wrap();
    ui.allocate_space(area.size());
    let mut table = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    table.set_clip_rect(ui.clip_rect().intersect(area));
    table.spacing_mut().item_spacing.y = 0.;
    let h = d.px(if small { 42. } else { 34. });
    let mut scroll = ScrollArea::vertical()
        .id_salt(("members", row.room))
        .auto_shrink([false, false]);
    if std::mem::take(&mut s.reset_scroll) {
        scroll = scroll.vertical_scroll_offset(0.);
    }
    scroll.show_rows(&mut table, h, lines.len(), |ui, range| {
        for i in range {
            let node = lines[i].node;
            let (level, name, meta, target) = match node {
                Node::Spec(id) => (
                    0,
                    id.map(crate::room_tree::spec_name)
                        .unwrap_or_else(|| "未知或其他".to_owned()),
                    String::new(),
                    None,
                ),
                Node::Category(_, unit) => (
                    1,
                    if unit {
                        format!("最小交付单元（{} 个）", lines[i].groups)
                    } else {
                        format!("非最小交付单元（{} 类）", lines[i].groups)
                    },
                    String::new(),
                    None,
                ),
                Node::Group(idx) => {
                    let u = &data.units[idx];
                    let ty =
                        u.id.map(|id| format!("{}  {}", u.noun, id.to_e3d_id()))
                            .unwrap_or_default();
                    (
                        2,
                        if u.id.is_some() {
                            u.label()
                        } else {
                            u.noun.clone()
                        },
                        ty,
                        u.id,
                    )
                }
                Node::Leaf(idx, j) => {
                    let m = &data.units[idx].members[j];
                    (
                        3,
                        if m.name.is_empty() {
                            m.noun.clone()
                        } else {
                            m.name.clone()
                        },
                        format!(
                            "{}  {}  {}",
                            m.noun,
                            m.id.to_e3d_id(),
                            data.attribution
                                .get(&m.id)
                                .map_or("", |v| v.status.as_str())
                        ),
                        Some(m.id),
                    )
                }
            };
            let mut r = block(ui, h);
            if selectable {
                let ids = s.matching(&data, Some(node));
                let selected = ids.iter().filter(|id| s.checked.contains(*id)).count();
                let mut all = selected > 0 && selected == ids.len();
                let check = egui::Checkbox::without_text(&mut all)
                    .indeterminate(selected > 0 && selected < ids.len());
                let cell = span(r, d.px(5.), d.px(23.));
                if ui.put(cell, check).changed() {
                    if all {
                        s.checked.extend(ids);
                    } else {
                        for id in ids {
                            s.checked.remove(&id);
                        }
                    }
                }
                r.min.x += d.px(29.);
            }
            let hit = ui.interact(
                r,
                ui.scope_id().with(("content", row.room, node)),
                Sense::click(),
            );
            if hit.hovered() || level == 0 {
                ui.painter().rect_filled(
                    r,
                    0,
                    if hit.hovered() {
                        t.bg_hover
                    } else {
                        t.accent_bg
                    },
                );
            }
            let ink = if level == 0 {
                t.accent_strong
            } else {
                t.text_primary
            };
            let inner = r.shrink2(vec2(pad, 0.));
            let x = level as f32 * d.px(if small { 11. } else { 21. });
            let indent = x + d.px(20.);
            let width = if small {
                inner.width() - indent - d.px(if target.is_some() { 110. } else { 69. })
            } else {
                inner.width() * 0.51 - indent - d.px(6.)
            };
            if level != 3 {
                paint(
                    ui,
                    span(inner, x, d.px(17.)),
                    Align2::LEFT_CENTER,
                    if s.open(node) { "▾" } else { "▸" },
                    Font::label(d),
                    ink,
                );
            }
            let mut title = span(inner, indent, width);
            if small && !meta.is_empty() {
                title.max.y = inner.center().y;
            }
            paint(
                ui,
                title,
                Align2::LEFT_CENTER,
                &name,
                if level < 2 {
                    Font::strong(d)
                } else {
                    Font::label(d)
                },
                ink,
            );
            if !meta.is_empty() {
                let loc = if small {
                    Rect::from_min_max(
                        pos2(title.left(), inner.center().y),
                        pos2(inner.right() - d.px(52.), inner.bottom()),
                    )
                } else {
                    span(inner, inner.width() * 0.51, inner.width() * 0.31)
                };
                paint(
                    ui,
                    loc,
                    Align2::LEFT_CENTER,
                    &meta,
                    Font::meta(d),
                    t.text_secondary,
                );
            }
            if level != 3 {
                let right = if target.is_some() { d.px(54.) } else { 0. };
                let count = span(inner, inner.width() - right - d.px(63.), d.px(63.));
                paint(
                    ui,
                    count,
                    Align2::RIGHT_CENTER,
                    lines[i].count,
                    Font::mono(d),
                    ink,
                );
            }
            let locate = span(inner, inner.width() - d.px(48.), d.px(48.));
            if target.is_some() {
                paint(
                    ui,
                    locate,
                    Align2::RIGHT_CENTER,
                    "定位",
                    Font::label(d),
                    t.accent_strong,
                );
            }
            if hit.clicked() {
                if let Some(id) = target
                    && (level == 3
                        || hit
                            .interact_pointer_pos()
                            .is_some_and(|p| locate.contains(p)))
                {
                    cmds.push(Cmd::LocateElement(id));
                    state.open = false;
                } else {
                    s.toggle(node);
                }
            }
            hit.on_hover_text(format!("{}  {}", name, meta));
            line(ui, r, t);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn mixed() -> Contents {
        let m = |id: u64| Member {
            id: RefU64(id),
            noun: "VALV".into(),
            name: format!("item-{id}"),
        };
        Contents {
            attribution: Default::default(),
            moved_in: 0,
            moved_out: 0,
            pending: 0,
            revision: None,
            units: vec![
                Unit {
                    id: None,
                    noun: "PANE".into(),
                    name: String::new(),
                    spec: Some(0),
                    members: vec![m(14)],
                },
                Unit {
                    id: Some(RefU64(3)),
                    noun: "BRAN".into(),
                    name: "/PIPE-01".into(),
                    spec: Some(1),
                    members: vec![m(11), m(12)],
                },
                Unit {
                    id: None,
                    noun: "VALV".into(),
                    name: String::new(),
                    spec: Some(1),
                    members: vec![m(13)],
                },
            ],
        }
    }
    #[test]
    fn discipline_then_two_categories_then_group_then_member() {
        let mut s = Inspector::default();
        let data = mixed();
        s.toggle(Node::Group(1));
        let list = s.lines(&data);
        assert_eq!(list[0].node, Node::Spec(Some(1)));
        assert_eq!(list[0].count, 3);
        assert_eq!(list[1].node, Node::Category(Some(1), true));
        assert_eq!(list[1].groups, 1);
        assert_eq!(list[2].node, Node::Group(1));
        assert_eq!(list[3].node, Node::Leaf(1, 0));
        assert_eq!(list[5].node, Node::Category(Some(1), false));
        assert_eq!(list[6].node, Node::Group(2));
        s.toggle(Node::Category(Some(1), true));
        assert!(!s.lines(&data).iter().any(|l| l.node == Node::Group(1)));
        assert_eq!(s.lines(&data)[0].count, 3);
    }
    #[test]
    fn searching_a_member_expands_its_unit_and_keeps_the_path() {
        let data = mixed();
        let s = Inspector {
            query: "item-12".into(),
            ..Default::default()
        };
        let list = s.lines(&data);
        assert_eq!(list.len(), 4);
        assert_eq!(list[3].node, Node::Leaf(1, 1));
        assert_eq!(list[0].count, 1);
        assert_eq!(data.members(), 4);
    }

    #[test]
    fn selection_honors_filters_even_inside_collapsed_groups() {
        let mut data = mixed();
        data.attribution.insert(
            RefU64(11),
            Attribution {
                status: "待复核".into(),
                ..Default::default()
            },
        );
        let mut s = Inspector::default();
        s.folded.insert(Node::Spec(Some(1)));
        assert_eq!(
            s.matching(&data, Some(Node::Category(Some(1), true))),
            vec![RefU64(11), RefU64(12)]
        );
        s.query = "item-12".into();
        assert_eq!(s.matching(&data, None), vec![RefU64(12)]);
        s.source = 3;
        assert!(s.matching(&data, None).is_empty());
        s.query.clear();
        assert_eq!(s.matching(&data, None), vec![RefU64(11)]);
    }
}
