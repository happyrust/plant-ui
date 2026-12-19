//! 两组精确选择按参考号求交。空集合表示不限，未知 SITE 是可独立选中的一项。
use super::*;
use std::collections::{BTreeMap, HashSet};

#[derive(Default)]
pub(super) struct Picker {
    pub(super) selected: HashSet<Option<RefU64>>,
    query: String,
}

impl Picker {
    pub(super) fn admits(&self, key: Option<RefU64>) -> bool {
        self.selected.is_empty() || self.selected.contains(&key)
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        label: &str,
        width: f32,
        items: impl FnOnce() -> Vec<(Option<RefU64>, String)>,
    ) -> bool {
        let mut changed = false;
        let summary = if self.selected.is_empty() {
            "全部".into()
        } else {
            self.selected.len().to_string()
        };
        egui::ComboBox::from_id_salt(("room-scope", label))
            .width(width)
            .selected_text(format!("{label} {summary}"))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                ui.set_width((ui.ctx().content_rect().width() - 64.).clamp(165., 460.));
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                ui.spacing_mut().item_spacing = vec2(6., 4.);
                ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text(format!("搜索{label}名称或参考号"))
                        .desired_width(f32::INFINITY),
                );
                let needle = self.query.trim().to_lowercase();
                let options: Vec<_> = items()
                    .into_iter()
                    .filter(|(_, name)| needle.is_empty() || name.to_lowercase().contains(&needle))
                    .collect();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!options.is_empty(), Button::new("全选匹配项"))
                        .clicked()
                    {
                        self.selected.extend(options.iter().map(|(id, _)| *id));
                        changed = true;
                    }
                    if ui.button("清空").clicked() {
                        self.selected.clear();
                        self.query.clear();
                        changed = true;
                    }
                    ui.label(format!("已选 {}", self.selected.len()));
                });
                if options.is_empty() {
                    ui.label("没有匹配项");
                }
                ScrollArea::vertical()
                    .id_salt(label)
                    .max_height(230.)
                    .show_rows(ui, 24., options.len(), |ui, range| {
                        for (id, caption) in &options[range] {
                            let mut checked = self.selected.contains(id);
                            if ui
                                .push_id(id, |ui| {
                                    ui.add_sized(
                                        [ui.available_width(), 24.],
                                        egui::Checkbox::new(&mut checked, caption.as_str()),
                                    )
                                    .on_hover_text(caption)
                                })
                                .inner
                                .changed()
                            {
                                if checked {
                                    self.selected.insert(*id);
                                } else {
                                    self.selected.remove(id);
                                }
                                changed = true;
                            }
                        }
                    });
            });
        changed
    }
}

pub(super) fn scope_bar<'a>(
    ui: &mut Ui,
    state: &mut State,
    list: &'a List,
    d: Density,
    pad: f32,
    refreshing: bool,
    cmds: &mut Vec<Cmd>,
) -> Vec<&'a Row> {
    let tight = ui.available_width() < d.px(510.);
    let bar = block(ui, d.px(if tight { 70. } else { 38. })).shrink2(vec2(pad, 0.));
    // 换行布局会把控件居中在整条工具栏内，第二行会被表头遮住。
    let row = |bottom: bool| {
        if !tight {
            bar
        } else if bottom {
            Rect::from_min_max(pos2(bar.left(), bar.center().y), bar.max)
        } else {
            Rect::from_min_max(bar.min, pos2(bar.right(), bar.center().y))
        }
    };
    let mut controls = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(row(false))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    controls.spacing_mut().item_spacing = vec2(d.px(6.), d.px(3.));
    controls.spacing_mut().interact_size = vec2(d.px(30.), d.px(28.));
    let width = (bar.width() * 0.22).clamp(d.px(90.), d.px(178.));
    controls.spacing_mut().combo_width = width;
    let sites_changed = state.sites.show(&mut controls, "SITE", width, || {
        let mut sites = BTreeMap::new();
        for row in &list.rows {
            sites.entry(row.site).or_insert_with(|| row.site_caption());
        }
        let mut options: Vec<_> = sites.into_iter().collect();
        options.sort_by(|a, b| a.1.cmp(&b.1));
        options
    });
    let rooms_changed = state.rooms.show(&mut controls, "房间", width, || {
        list.rows
            .iter()
            .filter(|row| state.sites.admits(row.site))
            .map(|r| {
                (
                    Some(r.room),
                    format!(
                        "{} · {} · {} · {} · {}",
                        r.number(),
                        r.room_code.as_deref().unwrap_or("—"),
                        r.name,
                        r.site_label(),
                        r.room.to_e3d_id()
                    ),
                )
            })
            .collect()
    });
    if sites_changed || rooms_changed {
        state.reset_results();
    }
    if controls
        .button(if tight { "重置" } else { "清空筛选" })
        .clicked()
    {
        state.clear_query();
        state.scroll = true;
    }
    let visible = state.visible(&list.rows);
    let count = visible.len();
    let hidden = state.rooms.selected.len().saturating_sub(
        list.rows
            .iter()
            .filter(|r| state.sites.admits(r.site) && state.rooms.selected.contains(&Some(r.room)))
            .count(),
    );
    let reason = if state.exporting {
        "正在导出"
    } else if refreshing || list.counting {
        "正在刷新或统计，请稍候"
    } else if list.legacy {
        "旧版模型服务的清单可能漏掉命名异常房间，请升级后导出"
    } else if let Some(error) = list.error.as_deref() {
        error
    } else if list.degraded {
        "清单不完整，请刷新后重试"
    } else if count == 0 {
        "没有匹配的房间"
    } else {
        ""
    };
    if tight {
        controls = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(row(true))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        controls.spacing_mut().item_spacing.x = d.px(6.);
        controls.spacing_mut().interact_size.y = d.px(28.);
    }
    let text = if state.exporting {
        "导出中…".into()
    } else {
        format!("导出明细（{count} 间）")
    };
    let export = controls
        .add_enabled(reason.is_empty(), Button::new(text))
        .on_disabled_hover_text(reason)
        .on_hover_text("按筛选范围导出 Excel，含最小交付单元与构件明细");
    if export.clicked() {
        state.exporting = true;
        state.export_message = None;
        cmds.push(Cmd::ExportRooms(visible.iter().copied().cloned().collect()));
    }
    if hidden > 0 {
        controls
            .add(egui::Label::new(format!("{hidden} 间已选房间不在范围内")).truncate())
            .on_hover_text("选择已保留，可清空筛选");
    }
    if hidden == 0
        && (reason.is_empty() || state.exporting)
        && let Some(msg) = &state.export_message
    {
        controls
            .add(egui::Label::new(msg).truncate())
            .on_hover_text(msg);
    }
    visible
}
