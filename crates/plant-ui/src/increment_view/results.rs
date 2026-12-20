//! 分类、页内搜索和展开只影响已加载结果。跨页组合筛选由服务端处理。
use std::{collections::HashSet, str::FromStr};

use egui::{
    Align, Button, Label, Layout, Margin, Rect, RichText, ScrollArea, Sense, TextEdit, Ui,
    UiBuilder, vec2,
};

use super::{PAGE_SIZE, Report, Row};
use crate::{
    Cmd, RefU64,
    style::{
        theme_tokens::Font,
        tokens::{Density, Status, Tokens, radius, space},
    },
};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    #[default]
    All,
    Added,
    Modified,
    Deleted,
}

impl Kind {
    fn matches(self, row: &Row) -> bool {
        match self {
            Self::All => true,
            Self::Added => row.category == "added",
            Self::Modified => row.category == "modified",
            Self::Deleted => row.category == "deleted",
        }
    }
}

impl Row {
    fn title(&self) -> &str {
        if self.name.is_empty() {
            "未命名"
        } else {
            &self.name
        }
    }

    fn summary(&self, needle: &str) -> &str {
        self.reasons
            .iter()
            .find(|reason| needle.is_empty() || reason.to_ascii_lowercase().contains(needle))
            .or_else(|| self.reasons.first())
            .map(String::as_str)
            .unwrap_or(match self.category.as_str() {
                "added" => "本次保存新增",
                "deleted" => "本次保存已删除",
                _ => "未提供变化明细",
            })
    }

    fn contains(&self, needle: &str) -> bool {
        needle.is_empty()
            || [
                self.title(),
                self.renamed_from.as_deref().unwrap_or_default(),
                self.renamed_to.as_deref().unwrap_or_default(),
                &self.noun,
                self.old_refno.as_deref().unwrap_or_default(),
                self.new_refno.as_deref().unwrap_or_default(),
            ]
            .into_iter()
            .chain(self.reasons.iter().map(String::as_str))
            .any(|value| value.to_ascii_lowercase().contains(needle))
    }

    fn locate_key(&self) -> Option<RefU64> {
        if self.category == "deleted" || self.can_locate == Some(false) {
            return None;
        }
        RefU64::from_str(self.new_refno.as_deref()?)
            .ok()
            .filter(|key| key.is_valid())
    }
}

#[derive(Debug, Default)]
pub(super) struct Results {
    kind: Kind,
    search: String,
    expanded: Option<usize>,
    notes_open: bool,
    collapsed: HashSet<u32>,
}

impl Results {
    fn visible(&self, rows: &[Row]) -> Vec<usize> {
        let needle = self.search.trim().to_ascii_lowercase();
        rows.iter()
            .enumerate()
            .filter(|(_, row)| self.kind.matches(row) && row.contains(&needle))
            .map(|(index, _)| index)
            .collect()
    }

    fn categories(&mut self, ui: &mut Ui, t: &Tokens, r: &Report, paged: bool) -> bool {
        let before = self.kind;
        if paged {
            ui.colored_label(t.text_secondary, "本页筛选");
        }
        for (kind, title, status, total) in [
            (Kind::All, "全部", Status::Info, r.total),
            (Kind::Added, "新增", Status::Success, r.added),
            (Kind::Modified, "修改", Status::Info, r.modified),
            (Kind::Deleted, "删除", Status::Error, r.deleted),
        ] {
            let n = if paged {
                r.items.iter().filter(|row| kind.matches(row)).count()
            } else {
                total
            };
            let (fg, bg) = t.status(status);
            let selected = self.kind == kind;
            let mut button =
                Button::new(RichText::new(format!("{title} {n}")).color(fg)).selected(selected);
            if selected {
                button = button.fill(bg).stroke((1.0, fg));
            }
            let response = ui.add(button);
            if response.clicked() {
                self.kind = kind;
            }
            if paged {
                response.on_hover_text(format!("本页 {n} 条，整个查询范围 {total} 条"));
            }
        }
        before != self.kind
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        d: Density,
        r: &Report,
        cursor: usize,
        cmds: &mut Vec<Cmd>,
    ) -> Option<usize> {
        let paged =
            r.saves.is_none() && (cursor > 0 || r.next_cursor.is_some() || r.total > PAGE_SIZE);
        let mut page = None;
        let mut reset_scroll = false;
        let mut visible = Vec::new();
        let wide = ui.available_width() >= d.px(1140.0);
        let notes = notes(r, paged);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(d.px(space::S1), d.px(space::S1));
            let summary = if let Some(saves) = &r.saves {
                format!(
                    "DB {} · 已检查 {} / {} 次保存 · 已加载 {} 条",
                    r.dbnum,
                    saves.checked,
                    saves.total,
                    r.items.len()
                )
            } else {
                format!(
                    "DB {} · {} 个{}",
                    r.dbnum,
                    r.total,
                    if r.by_unit { "交付单元" } else { "构件" }
                )
            };
            ui.label(
                RichText::new(summary)
                    .font(Font::title(d))
                    .color(t.text_primary),
            );
            if let Some(saves) = &r.saves
                && saves.continuation.is_some()
            {
                let more = if saves.groups.last().is_some_and(|g| g.len < g.total) {
                    "加载本次剩余明细"
                } else {
                    "加载更早"
                };
                if ui.button(more).clicked() {
                    page = Some(0);
                }
            }
            ui.add_space(d.px(space::S1));
            if r.total > 0 {
                reset_scroll |= self.categories(ui, t, r, paged);
                ui.add_space(d.px(space::S1));
                let hint = if r.saves.is_some() {
                    "搜索已加载的记录"
                } else if paged {
                    "本页搜索名称、参考号、变化"
                } else {
                    "搜索名称、参考号、变化"
                };
                reset_scroll |= ui
                    .add(
                        TextEdit::singleline(&mut self.search)
                            .id_salt("increment-search")
                            .hint_text(hint)
                            .desired_width(d.px(if wide { 225.0 } else { 175.0 })),
                    )
                    .on_hover_text("匹配名称、类型、前后参考号和变化说明，英文字母不区分大小写")
                    .changed();
                if self.kind != Kind::All || !self.search.is_empty() {
                    if ui.button("清除筛选").clicked() {
                        self.kind = Kind::All;
                        self.search.clear();
                        reset_scroll = true;
                    }
                    visible = self.visible(&r.items);
                    ui.colored_label(t.text_secondary, format!("匹配 {} 条", visible.len()));
                } else {
                    visible = (0..r.items.len()).collect();
                }
            }
            if !notes.is_empty() {
                ui.add_space(d.px(space::S1));
                let label = if r.warnings.is_empty() {
                    "筛选说明".into()
                } else {
                    format!("说明 · {} 条提示", r.warnings.len())
                };
                let color = if r.warnings.is_empty() {
                    t.text_secondary
                } else {
                    t.warn
                };
                if ui
                    .selectable_label(self.notes_open, RichText::new(label).color(color))
                    .on_hover_text(notes.join("\n"))
                    .clicked()
                {
                    self.notes_open = !self.notes_open;
                    reset_scroll = true;
                }
                if wide && !paged && r.unassigned > 0 {
                    ui.label(
                        RichText::new(format!("未归属单元 {} 条", r.unassigned))
                            .font(Font::body(d))
                            .color(t.text_secondary),
                    );
                }
                if wide && !paged && r.hidden_renumbered > 0 {
                    ui.label(
                        RichText::new(format!("已隐藏纯换号 {} 条", r.hidden_renumbered))
                            .font(Font::body(d))
                            .color(t.text_secondary),
                    );
                }
                if let Some(n) = r.hidden_coordinate_roundoff {
                    ui.label(
                        RichText::new(format!("已隐藏坐标尾差 {n} 条"))
                            .font(Font::body(d))
                            .color(t.text_secondary),
                    );
                }
            }
            if paged {
                ui.add_space(d.px(space::S1));
                if ui.add_enabled(cursor > 0, Button::new("上一页")).clicked() {
                    page = Some(cursor.saturating_sub(PAGE_SIZE));
                }
                ui.label(format!(
                    "{} – {} / {}",
                    cursor + 1,
                    cursor + r.items.len(),
                    r.total
                ));
                if ui
                    .add_enabled(r.next_cursor.is_some(), Button::new("下一页"))
                    .clicked()
                {
                    page = r.next_cursor;
                }
            }
        });
        if reset_scroll {
            self.expanded = None;
        }
        let needle = self.search.trim().to_ascii_lowercase();
        let table = Columns::new(ui.available_width(), d);
        if !visible.is_empty() {
            table.header(ui, t, r.by_unit);
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut scroll = ScrollArea::vertical()
            .id_salt("increment-view")
            .min_scrolled_height(d.row_h())
            .auto_shrink([false, false]);
        if reset_scroll {
            scroll = crate::workbench::jump_scroll_to(ui, scroll, 0.0);
        }
        scroll.show(ui, |ui| {
            if self.notes_open {
                note_panel(ui, d, t, &notes);
            }
            if visible.is_empty() {
                ui.add_space(d.px(space::S2));
                ui.colored_label(t.text_secondary, empty_message(r, paged));
            }
            let mut groups = r.saves.iter().flat_map(|s| &s.groups);
            let mut end = 0;
            let mut current = None;
            for index in visible {
                if r.saves.is_some() && index >= end {
                    let mut group = groups.next();
                    while let Some(g) = group {
                        end += g.len;
                        if index < end {
                            break;
                        }
                        group = groups.next();
                    }
                    if let Some(g) = group {
                        current = Some(g.b);
                        let arrow = if self.collapsed.contains(&g.b) {
                            "▶"
                        } else {
                            "▼"
                        };
                        let stamp = super::local_stamp(g.saved_at.as_deref());
                        let count = if g.len < g.total {
                            format!(" · 已加载 {}/{}", g.len, g.total)
                        } else {
                            String::new()
                        };
                        let label = format!(
                            "{arrow}  {stamp}    新增 {}    修改 {}    删除 {}{count}",
                            g.added, g.modified, g.deleted
                        );
                        if ui
                            .push_id(("save", g.b), |ui| {
                                ui.add_sized(
                                    [ui.available_width(), d.px(29.)],
                                    Button::new(
                                        RichText::new(label)
                                            .font(Font::strong(d))
                                            .color(t.accent_strong),
                                    )
                                    .fill(t.accent_bg),
                                )
                            })
                            .inner
                            .clicked()
                        {
                            if !self.collapsed.remove(&g.b) {
                                self.collapsed.insert(g.b);
                            }
                        }
                    }
                }
                if current.is_some_and(|id| self.collapsed.contains(&id)) {
                    continue;
                }
                let row = &r.items[index];
                let open = self.expanded == Some(index);
                let mut line = ui.new_child(
                    UiBuilder::new()
                        .scope_id(ui.scope_id().with(("change", index)))
                        .max_rect(ui.available_rect_before_wrap()),
                );
                let (rect, clicked) = table.row(&mut line, t, row, open, &needle, cmds);
                ui.advance_cursor_after_rect(rect);
                if clicked {
                    self.expanded = (!open).then_some(index);
                }
                if self.expanded == Some(index) {
                    let detail = details(ui, t, d, row, cmds);
                    if clicked && detail.bottom() > ui.clip_rect().bottom() {
                        ui.scroll_to_rect(rect, Some(Align::TOP));
                    }
                }
            }
        });
        page
    }
}

fn empty_message(r: &Report, paged: bool) -> &'static str {
    if r.total != 0 {
        if paged {
            "本页没有匹配项，请清除筛选或翻页查看"
        } else {
            "没有匹配项，请更换关键词或清除筛选"
        }
    } else if r.a.is_none() {
        "所选范围没有可比较的保存记录"
    } else if r.continuation().is_some() {
        "已检查的保存中没有匹配项，点击「加载更早」继续查询"
    } else if r.noun.is_some() || r.change_type.is_some() {
        "没有符合条件的变化，请调整构件类型或变化筛选"
    } else if r.name_contains.is_some() {
        "没有符合名称的变化，请修改名称筛选"
    } else if r.saves.is_some() {
        "所选保存中没有符合条件的变化"
    } else if r.hidden_coordinate_roundoff.is_some_and(|n| n > 0) {
        "仅有坐标尾差，取消勾选可查看"
    } else {
        "当前条件下没有净变化"
    }
}

fn notes(r: &Report, paged: bool) -> Vec<String> {
    let mut notes = Vec::new();
    if paged {
        notes.push(format!(
            "整个查询范围内新增 {}、修改 {}、删除 {}。分类和搜索仅筛选本页，翻页会清除本页筛选。",
            r.added, r.modified, r.deleted
        ));
    }
    if (r.name_contains.is_some() || r.noun.is_some() || r.change_type.is_some())
        && (r.hidden_renumbered > 0 || r.hidden_coordinate_roundoff.is_some() || r.unassigned > 0)
    {
        notes.push("隐藏及未归属数量按跨页筛选前的范围统计".into());
    }
    if r.hidden_renumbered > 0 {
        notes.push(format!("已隐藏纯换号 {} 条", r.hidden_renumbered));
    }
    if let Some(n) = r.hidden_coordinate_roundoff {
        notes.push(format!("已隐藏坐标尾差 {n} 条"));
    }
    if r.unassigned > 0 {
        notes.push(format!("未归属单元 {} 条", r.unassigned));
    }
    notes.extend(r.warnings.iter().cloned());
    notes
}

fn note_panel(ui: &mut Ui, d: Density, t: &Tokens, notes: &[String]) {
    egui::Frame::new()
        .fill(t.warn_bg)
        .inner_margin(d.px(space::S2) as i8)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = d.px(space::S1);
            for note in notes {
                ui.add(Label::new(RichText::new(note).color(t.text_primary)).wrap());
            }
        });
}

// 表头和每条记录使用相同的列边界。空间紧张时，类型与参考号移到明细。
struct Columns {
    density: Density,
    category: f32,
    name: f32,
    noun: f32,
    reference: f32,
    summary: f32,
    action: f32,
}

impl Columns {
    fn new(width: f32, d: Density) -> Self {
        let category = d.px(59.0);
        let action = d.px(72.0);
        let noun = if width >= d.px(720.0) {
            d.px(85.0)
        } else {
            0.0
        };
        let reference = if width >= d.px(860.0) {
            d.px(156.0)
        } else {
            0.0
        };
        let flex = (width - category - action - noun - reference - d.px(16.0)).max(0.0);
        let name = (flex * 0.42).clamp(d.px(90.0), d.px(345.0)).min(flex);
        Self {
            density: d,
            category,
            name,
            noun,
            reference,
            summary: flex - name,
            action,
        }
    }

    fn cells(&self, ui: &mut Ui, rect: Rect, mut add: impl FnMut(usize, &mut Ui)) {
        let mut x = rect.left();
        for (column, w) in [
            self.category,
            self.name,
            self.noun,
            self.reference,
            self.summary,
            self.action,
        ]
        .into_iter()
        .enumerate()
        {
            if w > 0.0 {
                let cell = Rect::from_min_size(egui::pos2(x, rect.top()), vec2(w, rect.height()));
                let mut child = ui.new_child(
                    UiBuilder::new()
                        .id_salt(column)
                        .layout(Layout::left_to_right(Align::Center))
                        .max_rect(cell.shrink2(vec2(3.0, 0.0))),
                );
                child.shrink_clip_rect(cell);
                add(column, &mut child);
                x += w;
            }
        }
    }

    fn header(&self, ui: &mut Ui, t: &Tokens, by_unit: bool) {
        let d = self.density;
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), d.px(23.0)));
        ui.painter().rect_filled(rect, 0.0, t.bg_header);
        let columns = [
            "变化",
            if by_unit {
                "交付单元名称"
            } else {
                "构件名称"
            },
            "类型",
            "参考号",
            "变化摘要",
            "操作",
        ];
        self.cells(ui, rect, |column, ui| {
            ui.add(
                Label::new(
                    RichText::new(columns[column])
                        .font(Font::strong(d))
                        .color(t.text_secondary),
                )
                .truncate(),
            );
        });
    }

    fn row(
        &self,
        ui: &mut Ui,
        t: &Tokens,
        row: &Row,
        open: bool,
        needle: &str,
        cmds: &mut Vec<Cmd>,
    ) -> (Rect, bool) {
        let d = self.density;
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), d.px(28.0)));
        if !ui.is_rect_visible(rect) {
            return (rect, false);
        }
        let mut clicked = false;
        let (tag, status) = match row.category.as_str() {
            "added" => ("新增", Status::Success),
            "modified" => ("修改", Status::Info),
            "deleted" => ("删除", Status::Error),
            _ => ("未知", Status::Neutral),
        };
        let (fg, bg) = t.status(status);
        if open || ui.rect_contains_pointer(rect) {
            ui.painter()
                .rect_filled(rect, 0.0, if open { t.accent_bg } else { t.bg_hover });
        }
        ui.painter().hline(
            rect.x_range(),
            rect.bottom(),
            (1.0, t.border.gamma_multiply(0.6)),
        );
        self.cells(ui, rect, |column, ui| match column {
            0 => {
                let badge = Rect::from_center_size(
                    egui::pos2(ui.cursor().left() + d.px(21.), rect.center().y),
                    vec2(d.px(42.), d.px(21.)),
                );
                ui.painter().rect_filled(badge, radius::SM, bg);
                ui.put(
                    badge,
                    Label::new(RichText::new(tag).font(Font::body(d)).color(fg)),
                );
            }
            1 => {
                clicked |= ui
                    .add(
                        Label::new(
                            RichText::new(row.title())
                                .font(Font::strong(d))
                                .color(t.text_primary),
                        )
                        .truncate()
                        .sense(Sense::click()),
                    )
                    .on_hover_text(row.title())
                    .clicked();
            }
            2 => {
                ui.add(
                    Label::new(
                        RichText::new(&row.noun)
                            .font(Font::mono(d))
                            .color(t.text_secondary),
                    )
                    .truncate(),
                );
            }
            3 => {
                let reference = row.new_refno.as_ref().or(row.old_refno.as_ref());
                if let (Some(reference), Some(key)) = (reference, row.locate_key()) {
                    if ui
                        .link(RichText::new(reference).font(Font::mono(d)))
                        .on_hover_text("在三维视图中定位")
                        .clicked()
                    {
                        cmds.push(Cmd::LocateElement(key));
                    }
                } else {
                    ui.add(
                        Label::new(
                            RichText::new(reference.map_or("—", String::as_str))
                                .font(Font::mono(d))
                                .color(t.text_secondary),
                        )
                        .truncate(),
                    );
                }
            }
            4 => {
                if row.reasons.len() > 1 {
                    ui.label(
                        RichText::new(format!("{} 条", row.reasons.len()))
                            .font(Font::meta_strong(d))
                            .color(t.accent_strong),
                    )
                    .on_hover_text("返回的说明条数，展开明细可逐条查看");
                }
                clicked |= ui
                    .add(
                        Label::new(RichText::new(row.summary(needle)).color(t.text_primary))
                            .truncate()
                            .sense(Sense::click()),
                    )
                    .clicked();
            }
            _ => {
                clicked |= ui
                    .add(
                        Button::new(
                            RichText::new(if open { "收起" } else { "明细" })
                                .color(t.accent_strong),
                        )
                        .frame(false),
                    )
                    .clicked();
            }
        });
        (rect, clicked)
    }
}

fn details(ui: &mut Ui, t: &Tokens, d: Density, row: &Row, cmds: &mut Vec<Cmd>) -> Rect {
    egui::Frame::new()
        .fill(t.bg_header)
        .inner_margin(Margin::symmetric(
            d.px(space::S4) as i8,
            d.px(space::S2) as i8,
        ))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = d.px(space::S1);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(row.title())
                        .font(Font::strong(d))
                        .color(t.text_primary),
                );
                ui.colored_label(t.text_secondary, &row.noun);
                if let Some(old) = &row.renamed_from {
                    ui.label(format!("原名称 {old}"));
                }
                if let Some(new) = &row.renamed_to {
                    ui.label(format!("改名为 {new}"));
                }
                if let Some(old) = &row.old_refno {
                    ui.label(format!("原参考号 {old}"));
                }
                if let Some(new) = &row.new_refno {
                    if row.can_locate == Some(false) {
                        ui.label(format!("当时参考号 {new}"));
                        ui.colored_label(t.text_secondary, "当前不可定位");
                    } else {
                        ui.label(format!("现参考号 {new}"));
                    }
                }
                if let Some(key) = row.locate_key() {
                    if ui.button("树定位").clicked() {
                        cmds.push(Cmd::LocateInTree(key));
                    }
                    if ui.button("三维定位").clicked() {
                        cmds.push(Cmd::LocateElement(key));
                    }
                }
            });
            if row.reasons.is_empty() {
                ui.label(row.summary(""));
            }
            for reason in &row.reasons {
                ui.add(Label::new(format!("•  {reason}")).wrap());
            }
        })
        .response
        .rect
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(category: &str, name: &str) -> Row {
        Row {
            can_locate: None,
            renamed_from: None,
            renamed_to: None,
            category: category.to_owned(),
            name: name.to_owned(),
            noun: "EQUI".into(),
            old_refno: Some("24384/27899".into()),
            new_refno: Some("24384/110497".into()),
            reasons: vec!["成员修改".into(), "XLEN 从 1600 改成 2000".into()],
        }
    }

    #[test]
    fn search_combines_with_category_and_keeps_original_row_identity() {
        let rows = [
            row("added", "/A"),
            row("modified", "/A"),
            row("deleted", "/B"),
        ];
        let mut view = Results {
            kind: Kind::Modified,
            ..Default::default()
        };
        for term in [" /a ", "equi", "27899", "110497", "修改", "xlen", "2000"] {
            view.search = term.into();
            assert_eq!(view.visible(&rows), [1], "{term}");
        }
        view.search = "/b".into();
        assert!(view.visible(&rows).is_empty());
        view.kind = Kind::Deleted;
        assert_eq!(view.visible(&rows), [2]);
        view.kind = Kind::All;
        view.search.clear();
        assert_eq!(view.visible(&rows), [0, 1, 2]);
    }

    #[test]
    fn search_surfaces_the_matching_change_without_reordering_details() {
        let item = row("modified", "/B");
        assert_eq!(item.summary("xlen"), "XLEN 从 1600 改成 2000");
        assert_eq!(item.summary("2000"), item.reasons[1]);
        assert_eq!(item.summary("27899"), "成员修改");
        assert_eq!(item.summary(""), "成员修改");
    }

    #[test]
    fn results_clicks_filter_expand_and_locate_without_querying() {
        use egui::{Event, Modifiers, PointerButton, RawInput, pos2};
        let ctx = egui::Context::default();
        let mut view = Results::default();
        let mut vm = crate::task_queue::Vm::default();
        let mut state = super::super::State {
            db: "8000".into(),
            ..Default::default()
        };
        state.test_loaded_page(&mut vm);
        let mut report = vm.increment.result.take().unwrap().unwrap();
        report.items = vec![
            row("added", "/A"),
            row("modified", "/B"),
            row("deleted", "/C"),
        ];
        report.total = 3;
        report.added = 1;
        report.modified = 1;
        report.deleted = 1;
        report.next_cursor = None;
        let mut commands = vec![];
        let mut paint = |events| {
            let mut out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1400., 540.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    assert_eq!(
                        view.show(
                            ui,
                            &Tokens::light(),
                            Density::Standard,
                            &report,
                            0,
                            &mut commands
                        ),
                        None
                    );
                },
            );
            out.textures_delta.clear();
            out.shapes
                .into_iter()
                .filter_map(|item| {
                    if let egui::Shape::Text(text) = item.shape {
                        Some((
                            text.galley.text().to_owned(),
                            text.galley.rect.translate(text.pos.to_vec2()).center(),
                        ))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        };
        paint(vec![]);
        let mut labels = paint(vec![]);
        for (button, present, absent) in [
            ("修改 1", "/B", "/A"),
            ("明细", "原参考号 24384/27899", "/C"),
            ("树定位", "现参考号 24384/110497", "/C"),
            ("三维定位", "现参考号 24384/110497", "/C"),
            ("收起", "/B", "三维定位"),
            ("清除筛选", "/C", "清除筛选"),
        ] {
            let pos = labels
                .iter()
                .find(|(label, _)| label == button)
                .unwrap_or_else(|| panic!("找不到 {button}: {labels:?}"))
                .1;
            for pressed in [true, false] {
                paint(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
            labels = paint(vec![]);
            assert!(
                labels.iter().any(|(label, _)| label == present),
                "{button} → {present}: {labels:?}"
            );
            assert!(
                !labels.iter().any(|(label, _)| label == absent),
                "{button}: {labels:?}"
            );
        }
        assert!(
            matches!(&commands[..], [Cmd::LocateInTree(tree),Cmd::LocateElement(key)] if tree == key && *key == RefU64::from_two_nums(24384,110497))
        );
    }

    #[test]
    fn choices_reset_with_page_or_site_changes() {
        let mut vm = crate::task_queue::Vm::default();
        let mut state = super::super::State {
            db: "8000".into(),
            ..Default::default()
        };
        state.test_loaded_page(&mut vm);
        for change_site in [false, true] {
            state.results = Results {
                collapsed: Default::default(),
                kind: Kind::Deleted,
                search: "A".into(),
                expanded: Some(2),
                notes_open: true,
            };
            if change_site {
                state.open_node(RefU64::from_two_nums(24384, 20), "SITE", "/NEW", Some(8000));
            } else {
                state.submit(&vm, Some((4, 1214)), PAGE_SIZE, &mut vec![]);
            }
            assert!(state.results.search.is_empty());
            assert_eq!(state.results.kind, Kind::All);
            assert_eq!(state.results.expanded, None);
            assert!(!state.results.notes_open);
        }
    }

    #[test]
    fn locate_only_current_valid_reference() {
        let mut item = row("modified", "坐标");
        item.can_locate = Some(false);
        assert!(item.locate_key().is_none());
        item.can_locate = None;
        assert!(row("deleted", "旧构件").locate_key().is_none());
        assert_eq!(
            item.locate_key(),
            Some(RefU64::from_two_nums(24384, 110497))
        );
        item.new_refno = Some("invalid".into());
        assert_eq!(item.locate_key(), None);
        item.new_refno = None;
        assert_eq!(item.locate_key(), None);
    }
    #[test]
    fn save_groups_collapse_independently_and_more_is_an_explicit_action() {
        use egui::{Event, Modifiers, PointerButton, RawInput, pos2};
        let ctx = egui::Context::default();
        let mut results = Results::default();
        let mut vm = crate::task_queue::Vm::default();
        super::super::State::default().test_loaded_page(&mut vm);
        let mut r = vm.increment.result.take().unwrap().unwrap();
        r.view = super::super::View::Saves;
        r.items = vec![row("modified", "/LATEST"), row("added", "/EARLIER")];
        r.total = 2;
        r.modified = 1;
        r.added = 1;
        r.next_cursor = None;
        r.saves = Some(
            serde_json::from_value(serde_json::json!({
                "checked":2,"total":8,"continuation":"load-earlier","groups":[
                    {"a":7,"b":13,"saved_at":"2026-12-19T12:00:00Z","offset":0,
                     "len":1,"total":1,"added":0,"modified":1,"deleted":0},
                    {"a":3,"b":7,"saved_at":"2026-12-14T12:00:00Z","offset":0,
                     "len":1,"total":1,"added":1,"modified":0,"deleted":0}
                ]
            }))
            .unwrap(),
        );
        let mut paint = |events| {
            let mut action = None;
            let mut frame = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1200., 430.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let next =
                        results.show(ui, &Tokens::light(), Density::Standard, &r, 0, &mut vec![]);
                    action = action.or(next);
                },
            );
            frame.textures_delta.clear();
            let labels = frame
                .shapes
                .into_iter()
                .filter_map(|shape| {
                    if let egui::Shape::Text(t) = shape.shape {
                        Some((
                            t.galley.text().to_owned(),
                            t.galley.rect.translate(t.pos.to_vec2()).center(),
                        ))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            (labels, action)
        };
        paint(vec![]);
        let (mut labels, _) = paint(vec![]);
        for (needle, more) in [("▼", false), ("▶", false), ("加载更早", true)] {
            let p = labels
                .iter()
                .find(|(s, _)| s.starts_with(needle))
                .unwrap_or_else(|| panic!("找不到 {needle} {labels:?}"))
                .1;
            let mut action = None;
            for pressed in [true, false] {
                action = action.or(paint(vec![
                    Event::PointerMoved(p),
                    Event::PointerButton {
                        pos: p,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ])
                .1);
            }
            assert_eq!(action.is_some(), more);
            labels = paint(vec![]).0;
            assert!(labels.iter().any(|(s, _)| s == "/EARLIER"));
            assert_eq!(labels.iter().any(|(s, _)| s == "/LATEST"), needle != "▼");
        }
    }
}
