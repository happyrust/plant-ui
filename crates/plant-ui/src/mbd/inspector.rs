//! 单个求解包的明细。行号只对当前 Drawing 有效，按直段分组也不重排绘制记录。
use super::{Drawing, Kind, Options, Presentation, Record, layout::Visibility};
use crate::style::theme_tokens::Font;
use crate::{
    Cmd, ModelAction,
    style::tokens::{Density, Tokens},
};
use egui::{Align, Button, Layout, RichText, Ui, vec2};
use egui_phosphor::regular as ph;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Default, Clone)]
pub(super) struct Inspector {
    pub list: bool,
    query: String,
    collapsed: BTreeSet<Option<usize>>,
    reveal: bool,
    previous: Option<(String, BTreeSet<Option<usize>>, f32)>,
    offset: f32,
    restore_offset: Option<f32>,
    // State::sync 在换包时重建 Inspector。仅搜索或折叠变化需要重排列表。
    rows: Option<Arc<Rows>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Header(usize),
    Record(usize),
}

struct Rows {
    groups: Vec<(Option<usize>, Vec<usize>)>,
    visible: Vec<Row>,
    count: usize,
}

pub(super) struct View<'a> {
    pub drawing: &'a Drawing,
    pub visibility: &'a [Visibility],
    pub models: &'a [[[f32; 3]; 2]],
}

impl Record {
    pub(super) fn display_name(&self) -> &str {
        match (self.kind, self.category) {
            (Kind::Tag, Kind::Weld) => "焊号",
            (Kind::Weld, _) => "焊点",
            (Kind::Text, Kind::Angle) => "方向附注",
            (Kind::Text, Kind::Slope) => "坡度文字",
            (Kind::Line, Kind::Slope) => "坡度辅助线",
            (Kind::Tag | Kind::Line | Kind::Text, _) => {
                self.function.as_deref().unwrap_or(self.kind.name())
            }
            _ => self.kind.name(),
        }
    }

    fn matches(&self, search: &str) -> bool {
        if search.is_empty() {
            return true;
        }
        // 细分标签不能借用类别名匹配「位号」或「标高」，焊号也不能借用「焊点」。
        let category = match (self.kind, self.category) {
            (Kind::Tag, Kind::Tag) => search == Kind::Tag.name() || search == "标签",
            (Kind::Tag, _) => self.category.name().contains(search),
            _ => {
                self.category.name().contains(search)
                    || self.kind.name().contains(search)
                    || self
                        .function
                        .as_ref()
                        .is_some_and(|f| f.to_lowercase().contains(search))
            }
        };
        category
            || self.display_name().to_lowercase().contains(search)
            || self
                .label
                .as_ref()
                .is_some_and(|l| l.text.to_lowercase().contains(search))
            || self.id.to_lowercase().contains(search)
            || self.object.is_some_and(|r| r.to_string().contains(search))
    }

    // 相机使用源毫米。附注与主尺寸一起取景，标签包含引线终点。
    fn focus(&self, parent: Option<&Record>, models: &[[[f32; 3]; 2]]) -> Option<Cmd> {
        let mut min = glam::Vec3::splat(f32::INFINITY);
        let mut max = glam::Vec3::splat(f32::NEG_INFINITY);
        let mut add = |point: [f32; 3]| {
            let p = glam::Vec3::from(point);
            min = min.min(p);
            max = max.max(p);
        };
        let mut height = 10_f32;
        for record in std::iter::once(self).chain(parent) {
            height = height.max(record.height_mm.unwrap_or_default());
            if let Presentation::Flow { shaft, .. } = record.presentation {
                // 点击任一翼时仍以整支箭头为中心。
                add(shaft.from);
                add(shaft.to);
            } else {
                for line in &record.lines {
                    add(line.from);
                    add(line.to);
                }
            }
            if let Some(label) = &record.label {
                add(label.anchor);
            }
            match record.presentation {
                Presentation::Tag {
                    target, weld_point, ..
                } => {
                    if let Some(point) = target.or(weld_point) {
                        add(point);
                    }
                }
                Presentation::Linear {
                    running: Some(run), ..
                } => {
                    let offset = run.offset(record.height_mm.unwrap_or(run.height_mm));
                    for root in run.roots {
                        add(root);
                        add((glam::Vec3::from(root) + offset).to_array());
                    }
                }
                Presentation::Mark { position, .. } => add(position),
                _ => {}
            }
        }
        // 优先取相交构件的最小横截面。流向等标注在管壁外，允许在一个字高内
        // 找最近的构件，避免取景放大到只能看见管壁。
        let radius = models
            .iter()
            .filter_map(|&bounds| {
                let [lo, hi] = bounds.map(glam::Vec3::from);
                let radius = (hi - lo).min_element() * 0.5;
                let gap = (lo - max)
                    .max(min - hi)
                    .max(glam::Vec3::ZERO)
                    .length_squared();
                (gap <= height * height && radius > 0.).then_some((gap, radius))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)))
            .map(|(_, radius)| radius)
            .unwrap_or_default()
            .min(12. * height);
        let pad = radius.max(height).max((max - min).length() * 0.08);
        let (min, max) = (min - pad, max + pad);
        (min.is_finite() && max.is_finite()).then(|| {
            Cmd::Model(ModelAction::FocusBounds {
                min_mm: min.to_array(),
                max_mm: max.to_array(),
            })
        })
    }
}

impl Options {
    fn visibility(&mut self, drawing: &Drawing, indices: &[usize], visible: bool) {
        let hidden = Arc::make_mut(&mut self.hidden);
        for &index in indices {
            if visible {
                hidden.remove(&index);
            } else {
                hidden.insert(index);
            }
        }
        if !visible
            && self
                .selected
                .into_iter()
                .chain(self.selected_parent(drawing))
                .any(|i| indices.contains(&i))
        {
            self.selected = None;
        }
    }

    fn select(&mut self, drawing: &Drawing, index: usize) {
        if let Some(record) = drawing.records.get(index) {
            // 明确选择会恢复该条和必要的主项，其他隐藏状态保持不变。
            let hidden = Arc::make_mut(&mut self.hidden);
            hidden.remove(&index);
            if self.spatial
                && record.companion_of.is_some()
                && let Some(parent) = drawing.parent(index)
            {
                hidden.remove(&parent);
            }
            self.selected = Some(index);
        }
    }
}

fn groups(drawing: &Drawing, search: &str) -> Vec<(Option<usize>, Vec<usize>)> {
    let search = search.trim().trim_start_matches('=').to_lowercase();
    let alternate = search.contains('/').then(|| search.replace('/', "_"));
    let mut groups = BTreeMap::new();
    for (index, record) in drawing.records.iter().enumerate() {
        if record.matches(&search) || alternate.as_ref().is_some_and(|s| record.matches(s)) {
            groups
                .entry(record.isoline)
                .or_insert_with(Vec::new)
                .push(index);
        }
    }
    // Web 的尺寸/标注两分看图元本身，随安装角筛选的方向附注仍排在尺寸之后。
    for rows in groups.values_mut() {
        rows.sort_by_key(|&i| !matches!(drawing.records[i].kind, Kind::Linear | Kind::Angle));
    }
    let rest = groups.remove(&None);
    groups
        .into_iter()
        .chain(rest.map(|indices| (None, indices)))
        .collect()
}

impl Inspector {
    fn rows(&mut self, drawing: &Drawing) -> Arc<Rows> {
        self.rows
            .get_or_insert_with(|| {
                let search = self.query.trim();
                let groups = groups(drawing, search);
                let grouped = drawing.records.iter().any(|r| r.isoline.is_some());
                let mut visible = Vec::new();
                let mut count = 0;
                for (i, (key, indices)) in groups.iter().enumerate() {
                    count += indices.len();
                    if grouped {
                        visible.push(Row::Header(i));
                    }
                    if !search.is_empty() || !self.collapsed.contains(key) {
                        visible.extend(indices.iter().copied().map(Row::Record));
                    }
                }
                Arc::new(Rows {
                    groups,
                    visible,
                    count,
                })
            })
            .clone()
    }

    fn toggle_group(&mut self, key: Option<usize>) {
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        self.rows = None;
    }

    fn restore_search(&mut self) {
        if let Some((query, collapsed, offset)) = self.previous.take() {
            self.query = query;
            self.collapsed = collapsed;
            self.restore_offset = Some(offset);
            self.reveal = false;
            self.rows = None;
        }
    }

    pub fn reveal(&mut self, drawing: &Drawing, options: &mut Options, index: usize) {
        options.select(drawing, index);
        self.list = true;
        if !self.query.trim().is_empty()
            && !self.rows(drawing).visible.contains(&Row::Record(index))
        {
            self.previous = Some((
                std::mem::take(&mut self.query),
                self.collapsed.clone(),
                self.offset,
            ));
            self.rows = None;
        }
        if self.query.trim().is_empty() && self.collapsed.remove(&drawing.records[index].isoline) {
            self.rows = None;
        }
        self.reveal = true;
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        view: View<'_>,
        options: &mut Options,
        t: &Tokens,
        d: Density,
        cmds: &mut Vec<Cmd>,
    ) {
        let drawing = view.drawing;
        let reset_scroll = ui
            .horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let clear = ui.small_button("×").on_hover_text("清空搜索").clicked();
                    if clear {
                        self.query.clear();
                        ui.ctx().request_repaint();
                    }
                    ui.add(
                        egui::TextEdit::singleline(&mut self.query)
                            .align(egui::Align2::LEFT_CENTER)
                            .desired_width(f32::INFINITY)
                            .hint_text(if ui.available_width() < d.px(180.) {
                                "搜索标注"
                            } else {
                                "搜索尺寸、类型或构件编号"
                            }),
                    )
                    .changed()
                        || clear
                })
                .inner
            })
            .inner;
        if reset_scroll {
            self.previous = None;
            self.restore_offset = None;
            self.rows = None;
        }
        if self.previous.is_some()
            && (options.selected.is_none() || ui.small_button("返回筛选结果").clicked())
        {
            options.selected = None;
            self.restore_search();
        }
        let rows = self.rows(drawing);
        let searching = !self.query.trim().is_empty();
        ui.horizontal_wrapped(|ui| {
            if let Some([min_mm, max_mm]) = drawing.bounds_mm
                && ui.small_button("整管取景").clicked()
            {
                cmds.push(Cmd::Model(ModelAction::FocusBounds { min_mm, max_mm }));
            }
            if options.selected.is_some() && ui.small_button("取消高亮").clicked() {
                options.selected = None;
                self.restore_search();
            }
            if !options.hidden.is_empty()
                && ui
                    .small_button(format!("恢复 {} 条", options.hidden.len()))
                    .on_hover_text("撤销临时隐藏，保留类别筛选")
                    .clicked()
            {
                options.hidden = Arc::default();
            }
            if searching && rows.count > 0 {
                ui.weak(format!("匹配 {} 条", rows.count));
            }
        });
        if rows.groups.is_empty() {
            ui.weak("没有匹配的标注");
            return;
        }
        let visible = &rows.visible;
        let height = d.px(24.).max(ui.spacing().interact_size.y);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("records")
            .auto_shrink([false, true]);
        if let Some(offset) = self.restore_offset.take() {
            scroll = scroll.vertical_scroll_offset(offset);
        } else if std::mem::take(&mut self.reveal) {
            if let Some(i) = visible.iter().position(
                |row| matches!(row, Row::Record(index) if Some(*index) == options.selected),
            ) {
                let top = i as f32 * (height + ui.spacing().item_spacing.y);
                let available = ui.available_height();
                if top < self.offset || top + height > self.offset + available {
                    scroll =
                        scroll.vertical_scroll_offset((top + (height - available) * 0.5).max(0.));
                }
            }
        } else if reset_scroll {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        let output = scroll.show_rows(ui, height, visible.len(), |ui, range| {
            for i in range {
                let (rect, _) = ui.allocate_exact_size(
                    vec2((ui.available_width() - d.px(6.)).max(0.), height),
                    egui::Sense::hover(),
                );
                let mut row = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rect)
                        .id_salt(i)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                row.set_clip_rect(rect.intersect(ui.clip_rect()));
                row.spacing_mut().button_padding.x = d.px(4.);
                row.spacing_mut().item_spacing.x = d.px(4.);
                match visible[i] {
                    Row::Header(group) => {
                        let (key, ref rows) = rows.groups[group];
                        let active = !searching;
                        let closed = self.collapsed.contains(&key);
                        if active {
                            visibility_button(&mut row, drawing, options, rows, true);
                        }
                        let title = key.map_or_else(|| "未分段".into(), |i| format!("直段 {i}"));
                        let icon = if !active {
                            ""
                        } else if closed {
                            "+ "
                        } else {
                            "− "
                        };
                        let header = format!("{icon}{title} · {}", rows.len());
                        let response = if active {
                            let response = row.add(
                                Button::new(RichText::new(header).strong())
                                    .frame(false)
                                    .truncate(),
                            );
                            if response.clicked() {
                                self.toggle_group(key);
                                row.ctx().request_repaint();
                            }
                            response
                        } else {
                            row.add(egui::Label::new(RichText::new(header).strong()).truncate())
                                .on_hover_text("清空搜索后可折叠直段或切换整组显隐")
                        };
                        if let Some(info) = key.and_then(|i| drawing.isolines.get(&i)) {
                            let mm = |n: f32| {
                                egui::emath::format_with_decimals_in_range(n as f64, 0..=2)
                            };
                            let meta = format!(
                                "成员 {} · 字高 {} · OD {}",
                                info.members,
                                mm(info.height_mm),
                                mm(info.od_mm)
                            );
                            response.on_hover_text(format!("{meta} mm"));
                            if row.available_width() > d.px(40.) {
                                row.add(
                                    egui::Label::new(
                                        RichText::new(&meta)
                                            .font(Font::meta(d))
                                            .color(t.text_secondary),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(meta);
                            }
                        }
                    }
                    Row::Record(index) => record_row(&mut row, &view, index, options, t, d, cmds),
                }
            }
        });
        self.offset = output.state.clamped_offset().y;
    }
}

fn visibility_button(
    ui: &mut Ui,
    drawing: &Drawing,
    options: &mut Options,
    rows: &[usize],
    group: bool,
) {
    let count = rows.iter().filter(|i| options.hidden.contains(i)).count();
    let hidden = count == rows.len();
    let target = if group { "本组" } else { "这条标注" };
    let (icon, tip) = if hidden {
        (ph::EYE_SLASH, format!("恢复{target}"))
    } else if count > 0 {
        (
            ph::EYE_CLOSED,
            format!("已临时隐藏 {count}/{} 条，点击隐藏本组", rows.len()),
        )
    } else {
        (ph::EYE, format!("临时隐藏{target}"))
    };
    if ui.small_button(icon).on_hover_text(tip).clicked() {
        options.visibility(drawing, rows, hidden);
    }
}

fn record_row(
    ui: &mut Ui,
    view: &View<'_>,
    index: usize,
    options: &mut Options,
    t: &Tokens,
    d: Density,
    cmds: &mut Vec<Cmd>,
) {
    let drawing = view.drawing;
    let r = &drawing.records[index];
    let narrow = ui.available_width() < d.px(125.);
    if !narrow {
        visibility_button(ui, drawing, options, &[index], false);
    }
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui
            .small_button(ph::CROSSHAIR)
            .on_hover_text("定位并高亮标注")
            .clicked()
        {
            let parent = drawing
                .parent(index)
                .filter(|_| options.spatial)
                .map(|i| &drawing.records[i]);
            if let Some(cmd) = r.focus(parent, view.models) {
                options.select(drawing, index);
                cmds.push(cmd);
            }
        }
        if let Some(object) = r.object
            && ui.available_width() > d.px(130.)
            && ui
                .small_button(ph::TREE_STRUCTURE)
                .on_hover_text(format!("在模型树定位 {object}"))
                .clicked()
        {
            cmds.push(Cmd::LocateInTree(object));
        }
        let value = r
            .label
            .as_ref()
            .map(|l| l.text.replace('\n', " "))
            .unwrap_or_else(|| {
                r.object
                    .map(|id| id.to_string())
                    .unwrap_or_else(|| format!("#{}", index + 1))
            });
        let status = view.visibility.get(index).copied();
        let selected = options.selected == Some(index);
        let title = if narrow {
            value
        } else {
            format!("{}  {value}", r.display_name())
        };
        let mut text = RichText::new(title).font(Font::body(d));
        if status.is_some_and(|s| s != Visibility::Drawn) && !selected {
            text = text.color(t.text_muted);
        }
        let response = ui.add_sized(
            vec2(ui.available_width().max(0.), d.px(21.)),
            Button::selectable(selected, text).truncate(),
        );
        if response.clicked() {
            if selected {
                options.selected = None;
            } else {
                options.select(drawing, index);
            }
        }
        response.on_hover_ui(|ui| {
            ui.label(&r.id);
            if let Some(l) = &r.label {
                ui.label(&l.text);
            }
            if let Some(status) = status {
                ui.weak(status.description());
                if status != Visibility::Drawn {
                    ui.weak("用右侧准星定位并高亮");
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mbd::{Label, TagStyle};

    fn tag(id: &str, isoline: Option<usize>) -> Record {
        Record {
            id: id.into(),
            kind: Kind::Tag,
            category: Kind::Tag,
            function: None,
            isoline,
            object: None,
            lines: vec![],
            label: Some(Label {
                anchor: [400., 0., 20.],
                text: "PE 123".into(),
            }),
            height_mm: Some(25.),
            text_dir: None,
            text_up: None,
            presentation: Presentation::Tag {
                style: TagStyle::Card,
                target: Some([0., 0., 0.]),
                away: None,
                weld_point: None,
            },
            detail: false,
            companion_of: None,
        }
    }

    #[test]
    fn grouping_keeps_source_indices_and_search_handles_refno_and_label_formats() {
        let mut r = tag("T1", Some(3));
        r.object = Some("24381/7".parse().unwrap());
        r.label.as_mut().unwrap().text = "A/B".into();
        let drawing = Drawing {
            records: vec![
                tag("loose", None),
                r,
                tag("A2", Some(0)),
                tag("A3", Some(3)),
            ],
            ..Default::default()
        };
        assert_eq!(
            groups(&drawing, ""),
            [(Some(0), vec![2]), (Some(3), vec![1, 3]), (None, vec![0])]
        );
        for search in [" =24381/7 ", "24381_7", "a/B", "T1"] {
            assert_eq!(groups(&drawing, search), [(Some(3), vec![1])]);
        }
        assert_eq!(groups(&drawing, "位号"), groups(&drawing, ""));
        assert!(groups(&drawing, "不存在").is_empty());
    }

    #[test]
    fn search_distinguishes_weld_numbers_from_tags_and_keeps_category_matches() {
        let mut weld = tag("weld:number:17", Some(9));
        weld.category = Kind::Weld;
        weld.label.as_mut().unwrap().text = "A18".into();
        let mut mark = weld.clone();
        mark.id = "weld:mark:17".into();
        mark.kind = Kind::Weld;
        mark.label = None;
        let drawing = Drawing {
            records: vec![mark, weld, tag("tag:connection:1", Some(9))],
            ..Default::default()
        };
        for search in ["焊号", "a18"] {
            assert_eq!(groups(&drawing, search), [(Some(9), vec![1])]);
        }
        assert_eq!(groups(&drawing, "焊缝"), [(Some(9), vec![0, 1])]);
        for search in ["位号", "标高"] {
            assert_eq!(groups(&drawing, search), [(Some(9), vec![2])]);
        }
    }

    #[test]
    fn tag_search_uses_function_without_matching_every_tag_by_the_category_title() {
        let mut drawing = Drawing::default();
        for name in [
            "连接信息",
            "弯头信息",
            "位号",
            "标高",
            "ATTA信息",
            "管道名称",
        ] {
            let mut r = tag(name, Some(3));
            r.id = format!("t{}", drawing.records.len());
            r.function = Some(name.into());
            drawing.records.push(r);
        }
        for (search, index) in [
            ("连接", 0),
            ("弯头", 1),
            ("位号", 2),
            ("标高", 3),
            ("atta", 4),
            ("管道名称", 5),
        ] {
            assert_eq!(
                groups(&drawing, search),
                [(Some(3), vec![index])],
                "{search}"
            );
        }
        assert_eq!(drawing.records[0].display_name(), "连接信息");
        assert_eq!(groups(&drawing, "位号与标高"), groups(&drawing, ""));
        assert_eq!(groups(&drawing, "标签"), groups(&drawing, ""));
    }

    #[test]
    fn function_search_preserves_weld_and_direction_names_and_finds_flow_lines() {
        let mut weld = tag("w", None);
        weld.category = Kind::Weld;
        weld.function = Some("焊点".into());
        assert_eq!(weld.display_name(), "焊号");
        assert!(!weld.matches("焊点"));
        let mut note = tag("n", None);
        note.kind = Kind::Text;
        note.category = Kind::Angle;
        note.function = Some("元件偏转角度".into());
        assert_eq!(note.display_name(), "方向附注");
        assert!(note.matches("偏转角度"));
        let mut flow = tag("f", None);
        flow.kind = Kind::Line;
        flow.category = Kind::Line;
        flow.function = Some("流向".into());
        assert_eq!(flow.display_name(), "流向");
        assert!(flow.matches("辅助线"));
    }

    #[test]
    fn auxiliary_rows_can_be_found_by_purpose_and_primitive() {
        for (kind, category, name) in [
            (Kind::Text, Kind::Angle, "方向附注"),
            (Kind::Text, Kind::Slope, "坡度文字"),
            (Kind::Line, Kind::Slope, "坡度辅助线"),
        ] {
            let mut r = tag("aux", None);
            r.kind = kind;
            r.category = category;
            for query in [name, category.name(), kind.name()] {
                assert!(r.matches(query), "{query}");
            }
        }
    }

    #[test]
    fn dimensions_precede_annotations_stably_even_without_isolines() {
        let mut drawing = Drawing::default();
        for kind in [
            Kind::Text,
            Kind::Angle,
            Kind::Slope,
            Kind::Linear,
            Kind::Tag,
        ] {
            let mut record = tag(kind.name(), None);
            record.kind = kind;
            if kind == Kind::Text {
                record.category = Kind::Angle;
            }
            drawing.records.push(record);
        }
        assert_eq!(groups(&drawing, ""), [(None, vec![1, 3, 0, 2, 4])]);
        drawing.records[2].isoline = Some(4);
        drawing.records[3].isoline = Some(4);
        assert_eq!(
            groups(&drawing, ""),
            [(Some(4), vec![3, 2]), (None, vec![1, 0, 4])]
        );
    }

    #[test]
    fn matching_reveal_keeps_query_and_scroll() {
        let drawing = Drawing {
            records: vec![tag("A15", Some(1)), tag("A16", Some(1))],
            ..Default::default()
        };
        let mut list = Inspector {
            query: "A15".into(),
            offset: 15.,
            ..Default::default()
        };
        let mut options = Options::default();
        list.reveal(&drawing, &mut options, 0);
        assert_eq!(list.query, "A15");
        assert_eq!(list.rows(&drawing).count, 1);
        assert_eq!(list.offset, 15.);
        assert!(list.previous.is_none());
    }

    #[test]
    fn outside_reveal_can_return_to_query() {
        let drawing = Drawing {
            records: vec![tag("A15", Some(1)), tag("A16", Some(1))],
            ..Default::default()
        };
        let mut list = Inspector {
            query: "A15".into(),
            offset: 80.,
            ..Default::default()
        };
        let mut options = Options::default();
        list.reveal(&drawing, &mut options, 1);
        assert_eq!(list.rows(&drawing).count, 2);
        list.restore_search();
        assert_eq!(list.rows(&drawing).count, 1);
        assert_eq!(list.restore_offset, Some(80.));
    }

    #[test]
    fn highlight_does_not_enable_sibling_category() {
        let drawing = Drawing {
            records: vec![tag("A15", None), tag("A16", None)],
            ..Default::default()
        };
        let mut options = Options {
            kinds: Kind::Linear.bit(),
            ..Default::default()
        };
        options.select(&drawing, 0);
        assert!(!options.shows(Kind::Tag));
        options.selected = None;
        assert_eq!(options.kinds, Kind::Linear.bit());
    }

    #[test]
    fn visible_rows_are_reused_until_collapse_search_or_reveal() {
        let drawing = Drawing {
            records: vec![tag("A", Some(1)), tag("B", Some(1)), tag("C", Some(2))],
            ..Default::default()
        };
        let mut inspector = Inspector::default();
        let first = inspector.rows(&drawing);
        assert_eq!(first.count, 3);
        assert!(Arc::ptr_eq(&first, &inspector.rows(&drawing)));
        inspector.toggle_group(Some(1));
        assert_eq!(
            inspector.rows(&drawing).visible,
            [Row::Header(0), Row::Header(1), Row::Record(2)]
        );
        inspector.query = "B".into();
        inspector.rows = None;
        let found = inspector.rows(&drawing);
        assert_eq!(found.count, 1);
        assert_eq!(found.visible, [Row::Header(0), Row::Record(1)]);
        inspector.reveal(&drawing, &mut Options::default(), 0);
        assert_eq!(inspector.rows(&drawing).visible, first.visible);
    }

    #[test]
    fn reveal_temporarily_overrides_the_record_and_parent_without_rewriting_filters() {
        let mut note = tag("note", Some(1));
        note.companion_of = Some("dim".into());
        note.category = Kind::Text;
        let drawing = Drawing {
            records: vec![tag("dim", Some(1)), note, tag("other", None)],
            ..Default::default()
        };
        let mut inspector = Inspector {
            query: "other".into(),
            collapsed: [Some(1)].into(),
            ..Default::default()
        };
        let mut options = Options {
            kinds: Kind::Linear.bit(),
            ..Default::default()
        };
        options.visibility(&drawing, &[0, 1, 2], false);
        inspector.reveal(&drawing, &mut options, 1);
        assert!(inspector.list && inspector.query.is_empty() && inspector.collapsed.is_empty());
        assert_eq!(options.selected, Some(1));
        assert_eq!(*options.hidden, BTreeSet::from([2]));
        assert_eq!(options.kinds, Kind::Linear.bit());
        assert_eq!(options.selected_parent(&drawing), Some(0));
        inspector.restore_search();
        assert_eq!(inspector.query, "other");
        assert!(inspector.collapsed.contains(&Some(1)));
        options.visibility(&drawing, &[0], false);
        assert!(options.selected.is_none());
        options.spatial = false;
        options.select(&drawing, 1);
        assert!(options.hidden.contains(&0));
        assert_eq!(options.selected, Some(1));
        options.spatial = true;
        options.clear_hidden_selection(&drawing);
        assert!(options.selected.is_none());
        options.select(&drawing, 1);
        options.kinds &= !Kind::Tag.bit();
        options.clear_hidden_selection(&drawing);
        assert!(options.selected.is_none());
    }

    #[test]
    fn focus_frames_the_label_and_its_leader_in_source_millimetres() {
        let Some(Cmd::Model(ModelAction::FocusBounds { min_mm, max_mm })) =
            tag("elbo", None).focus(None, &[])
        else {
            panic!()
        };
        assert!(min_mm[0] < 0. && max_mm[0] > 400.);
        assert!(min_mm[1] < 0. && max_mm[1] > 0.);
        assert!(min_mm[2] < 0. && max_mm[2] > 20.);
    }

    #[test]
    fn focus_includes_the_parent_and_its_outer_dimension_row() {
        let mut host = tag("host", None);
        host.presentation = Presentation::Linear {
            running: Some(super::super::Running {
                roots: [[-1000., 0., 0.], [300., 0., 0.]],
                direction: [0., 1., 0.],
                surface_mm: 50.,
                height_mm: 25.,
                row: 4.,
            }),
            arrow_count: 0,
            small: false,
            secondary: false,
        };
        let Some(Cmd::Model(ModelAction::FocusBounds { min_mm, max_mm })) =
            tag("note", None).focus(Some(&host), &[])
        else {
            panic!()
        };
        assert!(min_mm[0] < -1000. && max_mm[0] > 400.);
        assert!(max_mm[1] > 250.);
    }

    #[test]
    fn flow_wing_frames_the_shaft_and_nearby_pipe_but_ignores_distant_geometry() {
        use crate::mbd::Line;
        let mut wing = tag("flow", Some(0));
        wing.kind = Kind::Line;
        wing.category = Kind::Line;
        wing.height_mm = Some(8.);
        wing.label = None;
        let shaft = Line {
            from: [101., -101., 0.],
            to: [101., -101., 24.],
        };
        wing.lines = vec![Line {
            from: shaft.to,
            to: [103., -103., 19.],
        }];
        wing.presentation = Presentation::Flow {
            arrow: 0,
            shaft,
            wing: Some(true),
        };
        let pipe = [[-97., -97., -300.], [97., 97., 2600.]];
        let farther = [[108., -103., 15.], [110., -99., 20.]];
        let remote = [[-100.; 3], [50.; 3]];
        let bounds = |models: &[_]| {
            let Some(Cmd::Model(ModelAction::FocusBounds { min_mm, max_mm })) =
                wing.focus(None, models)
            else {
                panic!()
            };
            [min_mm, max_mm]
        };
        assert_eq!(
            bounds(&[remote, farther, pipe]),
            [[4., -198., -97.], [198., -4., 121.]]
        );
        assert_eq!(bounds(&[remote]), bounds(&[]));
        assert_eq!(bounds(&[remote])[0][2], -10.);
    }

    #[test]
    fn small_mark_frames_local_cross_section_without_fitting_the_whole_pipe() {
        let mut mark = tag("weld", None);
        mark.label = None;
        mark.presentation = Presentation::Mark {
            position: [0.; 3],
            field: false,
        };
        mark.height_mm = Some(8.);
        let models = [
            [[-97., -98., -3000.], [97., 98., 0.]],
            [[-2000.; 3], [2000.; 3]],
            [[20.; 3], [40.; 3]],
        ];
        let Some(Cmd::Model(ModelAction::FocusBounds { min_mm, max_mm })) =
            mark.focus(None, &models)
        else {
            panic!()
        };
        assert_eq!(min_mm, [-97.; 3]);
        assert_eq!(max_mm, [97.; 3]);
    }
}
