//! 属性视图跟随选中对象，支持按名称、属性代码或值筛选，并按项目置顶常用字段。
//! 可编辑的标量在回车或失焦时提交到本次会话，非法数字保留到改正或撤销。
//! 引用、方位、数组和未设值保持只读，加载上一条记录时不允许写入。

use egui::{
    Align2, CornerRadius, CursorIcon, FontId, Margin, RichText, ScrollArea, Sense, Stroke,
    TextEdit, Ui, vec2,
};
use egui_phosphor::regular as ph;

use crate::Cmd;
use crate::style::theme_tokens::Font;
use crate::style::tokens::{Density, Tokens, radius, space};
use crate::style::widgets::{
    self, PaneNote, PaneState, PropRow, prop_row_edit, prop_row_ui, toggle,
};
use crate::vm::{PropKind, PropRowVm, PropsDataVm, PropsVm, RoomVm, WorkbenchVm};

pub fn show(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    if !vm.selection.is_empty() {
        egui::Frame::new()
            .fill(t.bg_panel)
            .inner_margin(Margin::symmetric(6, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    let live = vm.view3d.as_ref().is_some_and(|v| v.live);
                    if ui
                        .add_enabled(
                            live,
                            egui::Button::new(format!(
                                "{}  {}",
                                ph::CUBE_FOCUS,
                                if vm.isolated {
                                    "退出隔离".to_owned()
                                } else {
                                    vm.selection.scope_label("隔离")
                                },
                            ))
                            .selected(vm.isolated),
                        )
                        .clicked()
                    {
                        cmds.push(Cmd::Model(if vm.isolated {
                            crate::ModelAction::ExitIsolate
                        } else {
                            crate::ModelAction::Isolate {
                                refnos: vm.selection.to_vec(),
                                matching: crate::IsolateMatching::RefnoOrOwner,
                            }
                        }));
                    }
                    if ui
                        .add_enabled(
                            live,
                            egui::Button::new(format!(
                                "{}  {}",
                                ph::CROSSHAIR_SIMPLE,
                                vm.selection.scope_label("定位")
                            )),
                        )
                        .clicked()
                        && let Some(r) = vm.selection.primary()
                    {
                        cmds.push(Cmd::FocusTreeScope(r));
                    }
                    if ui.button(ph::X).on_hover_text("清空选择").clicked() {
                        cmds.push(Cmd::SetSelection(Default::default()));
                    }
                });
            });
    }
    let tab_id = ui.scope_id().with(("inspect-member", &vm.project));
    if vm.selection.len() > 1 {
        let mut inspect = ui.data(|m| m.get_temp::<bool>(tab_id)).unwrap_or(false);
        multiple(ui, t, d, vm, cmds, &mut inspect);
        ui.data_mut(|m| m.insert_temp(tab_id, inspect));
        if !inspect {
            return;
        }
        if matches!(&vm.props, PropsVm::Loading(_) | PropsVm::Uninit)
            || matches!(&vm.props,PropsVm::Ready(data) if Some(data.refno)!=vm.selection.primary())
        {
            note(ui, t, d, PaneState::Loading, ph::SPINNER, "主项属性加载中…");
            return;
        }
    } else {
        ui.data_mut(|m| m.remove::<bool>(tab_id));
    }
    match &vm.props {
        PropsVm::Uninit => {
            note(
                ui,
                t,
                d,
                PaneState::Uninit,
                ph::CURSOR_CLICK,
                "在模型树中选中元素查看属性",
            );
        }
        PropsVm::Loading(None) => {
            note(ui, t, d, PaneState::Loading, ph::SPINNER, "属性加载中…");
        }
        PropsVm::Loading(Some(data)) | PropsVm::Ready(data)
            if Some(data.refno) != vm.selection.primary() =>
        {
            note(
                ui,
                t,
                d,
                PaneState::Loading,
                ph::SPINNER,
                "正在加载当前对象属性…",
            );
        }
        PropsVm::Loading(Some(data)) => {
            // 上一份属性数据只负责撑住布局；查询未完成前产生的编辑命令不能落到旧元素。
            let mut ignored = Vec::new();
            ui.label(
                RichText::new("正在更新属性…")
                    .font(Font::meta(d))
                    .color(t.text_muted),
            );
            ui.add_enabled_ui(false, |ui| ready(ui, t, d, data, vm, &mut ignored));
        }
        // 查成功、就是一条属性都没有。这不是错误：没有可重试的动作，
        // 画成红的加一枚「重试」只会让人反复按（ADR-0026 / 计划 §5.5）。
        PropsVm::Verdict(verdict) => {
            note(ui, t, d, PaneState::Empty, ph::INFO, verdict);
        }
        // 重查的是当前选中元素；选中已经挪走的话 App 侧会把这条丢掉。
        PropsVm::Failed(reason) => {
            if note(ui, t, d, PaneState::Error, ph::WARNING, reason)
                && let Some(refno) = vm.selection.primary()
            {
                cmds.push(Cmd::RetryProps(refno));
            }
        }
        PropsVm::Ready(data) => ready(ui, t, d, data, vm, cmds),
    }
}

fn common_value<'a>(values: impl Iterator<Item = &'a str>) -> String {
    let mut first = None;
    let (mut valid, mut total, mut mixed) = (0, 0, false);
    for s in values {
        total += 1;
        if s.trim().is_empty() {
            continue;
        }
        valid += 1;
        if let Some(old) = first {
            mixed |= old != s;
        } else {
            first = Some(s);
        }
    }
    match first {
        None => "未加载".to_owned(),
        Some(_) if mixed && valid < total => format!("多个值 · 部分缺失 {valid}/{total}"),
        Some(_) if valid < total => format!("部分缺失 · {valid}/{total}"),
        Some(_) if mixed => format!("多个值 · {valid}/{total}"),
        Some(s) => s.to_owned(),
    }
}

fn type_counts(items: &[crate::vm::SelectionSummary]) -> String {
    let mut counts = std::collections::BTreeMap::new();
    for item in items {
        let kind = if item.noun.is_empty() {
            "未加载"
        } else {
            item.noun.as_str()
        };
        *counts.entry(kind).or_insert(0usize) += 1;
    }
    counts
        .into_iter()
        .map(|(noun, count)| format!("{noun} × {count}"))
        .collect::<Vec<_>>()
        .join("   ·   ")
}

fn multiple(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    cmds: &mut Vec<Cmd>,
    inspect: &mut bool,
) {
    let items = &vm.selection_summary;
    egui::Frame::new()
        .inner_margin(Margin::symmetric(8, 5))
        .fill(t.bg_panel)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = d.px(4.);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("已选 {} 项", vm.selection.len()))
                        .font(Font::strong(d))
                        .color(t.text_primary),
                );
                let counts = type_counts(items);
                ui.add(
                    egui::Label::new(
                        RichText::new(&counts)
                            .font(Font::meta(d))
                            .color(t.text_secondary),
                    )
                    .truncate(),
                )
                .on_hover_text(counts);
            });
            let list_h = (ui.available_height() * 0.28).clamp(d.row_h(), d.row_h() * 5.);
            ScrollArea::vertical()
                .id_salt("selection-list")
                .max_height(list_h)
                .show_rows(ui, d.row_h(), items.len(), |ui, range| {
                    for item in &items[range] {
                        ui.push_id(item.refno.0, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = d.px(3.);
                                let primary = vm.selection.primary() == Some(item.refno);
                                let title = if primary {
                                    format!("主项  ·  {}", item.name)
                                } else {
                                    item.name.clone()
                                };
                                let name = ui.add_sized(
                                    [(ui.available_width() - d.px(57.)).max(1.), d.row_h()],
                                    egui::Button::new(
                                        RichText::new(title)
                                            .font(Font::meta(d))
                                            .color(if primary { t.accent } else { t.text_primary }),
                                    )
                                    .selected(primary)
                                    .truncate(),
                                );
                                if name
                                    .on_hover_text(format!(
                                        "切换主项，保留多选和视角\n{}  {}  {}",
                                        item.noun,
                                        item.name,
                                        item.refno.to_e3d_id()
                                    ))
                                    .clicked()
                                {
                                    let mut selection = vm.selection.clone();
                                    selection.set_primary(item.refno);
                                    cmds.push(Cmd::SetSelection(selection));
                                    *inspect = true;
                                }
                                if ui
                                    .add_sized(
                                        [d.px(24.), d.row_h()],
                                        egui::Button::new(ph::CURSOR_CLICK).frame(false),
                                    )
                                    .on_hover_text("仅选此项")
                                    .clicked()
                                {
                                    cmds.push(Cmd::SetSelection(crate::vm::Selection::single(
                                        item.refno,
                                    )));
                                }
                                if ui
                                    .add_sized(
                                        [d.px(24.), d.row_h()],
                                        egui::Button::new(ph::X).frame(false),
                                    )
                                    .on_hover_text("从选择集中移除")
                                    .clicked()
                                {
                                    let mut selection = vm.selection.clone();
                                    selection.toggle(item.refno);
                                    cmds.push(Cmd::SetSelection(selection));
                                }
                            });
                        });
                    }
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(inspect, false, "共同属性");
                ui.selectable_value(inspect, true, "主项属性");
                if *inspect {
                    ui.label(
                        RichText::new("只读")
                            .font(Font::meta(d))
                            .color(t.text_muted),
                    );
                }
            });
            if *inspect {
                return;
            }
            ScrollArea::vertical()
                .id_salt("common-properties")
                .show(ui, |ui| {
                    let dbs: Vec<_> = items
                        .iter()
                        .map(|r| r.dbnum.map(|db| db.to_string()).unwrap_or_default())
                        .collect();
                    for (key, value) in [
                        ("类型", common_value(items.iter().map(|s| s.noun.as_str()))),
                        ("设计库", common_value(dbs.iter().map(String::as_str))),
                        ("名称", common_value(items.iter().map(|s| s.name.as_str()))),
                        ("参考号", format!("多个值 · {0}/{0}", items.len())),
                    ] {
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [d.px(65.), d.row_h()],
                                egui::Label::new(RichText::new(key).color(t.text_muted)),
                            );
                            ui.add(
                                egui::Label::new(RichText::new(&value).color(
                                    if value.starts_with("多个值") {
                                        t.accent
                                    } else {
                                        t.text_primary
                                    },
                                ))
                                .truncate(),
                            )
                            .on_hover_text(value);
                        });
                    }
                });
        });
}

#[test]
fn common_properties_distinguish_mixed_missing_and_equal() {
    assert_eq!(common_value(["PIPE", "BRAN"].into_iter()), "多个值 · 2/2");
    assert_eq!(common_value(["PIPE", "PIPE"].into_iter()), "PIPE");
    assert_eq!(common_value(["", ""].into_iter()), "未加载");
    assert_eq!(common_value(["PIPE", ""].into_iter()), "部分缺失 · 1/2");
    assert_eq!(
        common_value(["PIPE", "BRAN", ""].into_iter()),
        "多个值 · 部分缺失 2/3"
    );
}

fn matches_field(row: &PropRowVm, needle: &str) -> bool {
    if row.restricted() {
        return needle.is_empty() || row.key.to_lowercase().contains(needle);
    }
    needle.is_empty()
        || [&row.key, &row.attr, &row.value]
            .iter()
            .any(|s| s.to_lowercase().contains(needle))
}

fn ready(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    data: &PropsDataVm,
    vm: &WorkbenchVm,
    cmds: &mut Vec<Cmd>,
) {
    egui::Frame::new().fill(t.bg_panel).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ui.spacing_mut().item_spacing.y = 0.;
        current_element(ui, t, d, data, &vm.rooms, cmds);
        let filter_id = egui::Id::unique("props-filter").with((&vm.project, data.refno));
        let pins_id = egui::Id::unique("props-pins").with(&vm.project);
        let mut pins = ui
            .data(|m| m.get_temp::<Vec<String>>(pins_id))
            .unwrap_or_default();
        let mut filter = ui
            .data(|m| m.get_temp::<String>(filter_id))
            .unwrap_or_default();
        let mut reset_scroll = false;
        egui::Frame::new()
            .inner_margin(Margin::symmetric(8, 5))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let r = ui.add(
                        TextEdit::singleline(&mut filter)
                            .id(filter_id)
                            .event_filter(editor_keys())
                            .hint_text("筛选字段名或值")
                            .desired_width((ui.available_width() - d.px(35.)).max(32.)),
                    );
                    let cancel = ui
                        .memory(|m| m.had_focus_last_frame(filter_id) || m.has_focus(filter_id))
                        && ui
                            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                    if cancel {
                        r.surrender_focus();
                    }
                    if !filter.is_empty()
                        && (ui.button(ph::X).on_hover_text("清空筛选").clicked() || cancel)
                    {
                        filter.clear();
                        reset_scroll = true;
                    }
                    reset_scroll |= r.changed();
                    if reset_scroll {
                        ui.data_mut(|m| m.insert_temp(filter_id, filter.clone()));
                    }
                });
            });
        let needle = filter.trim().to_lowercase();
        let mut seen = std::collections::HashSet::new();
        let mut groups: [Vec<&PropRowVm>; 4] = Default::default();
        let mut editable = false;
        for (i, group) in [&data.common, &data.attrs, &data.udas]
            .into_iter()
            .enumerate()
        {
            for row in group {
                if !seen.insert(row.attr.as_str()) || !matches_field(row, &needle) {
                    continue;
                }
                editable |= row.can_edit();
                let target = if pins.contains(&row.attr) { 0 } else { i + 1 };
                groups[target].push(row);
            }
        }
        let total = seen.len();
        let count: usize = groups.iter().map(Vec::len).sum();
        ui.horizontal_wrapped(|ui| {
            ui.add_space(d.px(8.));
            ui.label(
                RichText::new(format!("{count} / {total}"))
                    .font(Font::meta_strong(d))
                    .color(t.accent),
            );
            let export: Vec<_> = groups
                .iter()
                .flatten()
                .copied()
                .filter(|r| !r.restricted())
                .collect();
            let scope = if needle.is_empty() {
                "全部可见字段"
            } else {
                "筛选结果"
            };
            if ui
                .add_enabled(!export.is_empty(), egui::Button::new(ph::COPY).frame(false))
                .on_hover_text(format!("复制{scope} · {} 项，排除受限字段", export.len()))
                .clicked()
            {
                ui.ctx().copy_text(group_text(&export));
            }
            let note = if count == 0 {
                "没有匹配字段"
            } else if editable && vm.selection.len() <= 1 {
                "编辑仅本次有效"
            } else {
                "只读"
            };
            ui.label(RichText::new(note).font(Font::meta(d)).color(t.text_muted))
                .on_hover_text("编辑只修改内存中的属性，重新加载后恢复。锁定字段为只读。");
        });
        let mut area = ScrollArea::vertical()
            .id_salt(("properties", data.refno))
            .auto_shrink([false, false]);
        if reset_scroll {
            area = super::jump_scroll_to(ui, area, 0.);
        }
        let mut toggle_pin = None;
        area.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            const SECTIONS: [&str; 4] = ["常用字段", "通用属性", "元件属性", "UDA 属性"];
            let scope = ui.scope_id();
            if needle.is_empty() {
                ui.horizontal(|ui| {
                    for (label, collapsed) in [("全部展开", false), ("全部折叠", true)] {
                        if ui.small_button(label).clicked() {
                            ui.data_mut(|store| {
                                for title in SECTIONS {
                                    store.insert_temp(scope.with(("props-sec", title)), collapsed);
                                }
                            });
                        }
                    }
                });
            }
            for (title, rows) in SECTIONS
                .into_iter()
                .zip(groups)
            {
                if !rows.is_empty() {
                    section(
                        ui,
                        t,
                        d,
                        data,
                        title,
                        &rows,
                        !needle.is_empty(),
                        vm.selection.len() > 1,
                        &mut toggle_pin,
                        cmds,
                    );
                }
            }
        });
        if let Some(attr) = toggle_pin {
            if let Some(index) = pins.iter().position(|s| s == &attr) {
                pins.remove(index);
            } else {
                pins.push(attr);
            }
            ui.data_mut(|m| m.insert_temp(pins_id, pins));
            ui.ctx().request_repaint();
        }
    });
}

fn current_element(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    data: &PropsDataVm,
    rooms: &RoomVm,
    cmds: &mut Vec<Cmd>,
) {
    egui::Frame::new()
        .fill(t.bg_header)
        .inner_margin(egui::Margin::same(space::S3 as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(space::S2, d.px(10.0));
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(super::noun_icon(&data.noun))
                        .font(FontId::proportional(d.px(16.0)))
                        .color(t.accent),
                );
                let title = if data.noun.is_empty() {
                    data.name.clone()
                } else {
                    format!("{} {}", data.noun, data.name)
                };
                ui.add(
                    egui::Label::new(
                        RichText::new(&title)
                            .font(Font::title(d))
                            .color(t.text_primary),
                    )
                    .truncate(),
                )
                .on_hover_text(title);
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(d.px(4.), d.px(3.));
                refno_chip(ui, t, d, &data.refno.to_e3d_id());
                if ui
                    .add(egui::Button::new(ph::COPY_SIMPLE).frame(false))
                    .on_hover_text("复制参考号")
                    .clicked()
                {
                    ui.ctx().copy_text(data.refno.to_e3d_id());
                }
                room_chip(ui, t, d, data, rooms, cmds);
            });
        });
    super::chrome::hairline(ui, t);
}

/// 标识行的房号芯片（S13-B 稿，计划决定 6）：最强归属那间房，点击打开
/// 「房间」页签。归属数据跟着选中走，与面板正显示的元素对不上号（切换中的
/// 过渡帧）或没有归属时不画——芯片指错房间比少一枚芯片糟得多。
fn room_chip(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    data: &PropsDataVm,
    rooms: &RoomVm,
    cmds: &mut Vec<Cmd>,
) {
    let strongest = match rooms {
        RoomVm::Ready(rooms) | RoomVm::Loading(Some(rooms)) if rooms.refno == data.refno => {
            rooms.relations.first()
        }
        _ => None,
    };
    let Some(rel) = strongest else {
        return;
    };
    let label = format!("{}  {}", ph::DOOR_OPEN, rel.room_num);
    let pad = d.px(8.0);
    let g = ui
        .painter()
        .layout_no_wrap(label, Font::mono_meta(d), t.accent);
    let (rect, resp) =
        ui.allocate_exact_size(vec2(g.size().x + pad * 2.0, d.px(20.0)), Sense::click());
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(radius::SM),
            if resp.hovered() {
                t.bg_hover
            } else {
                t.accent_bg
            },
        );
        ui.painter().galley(
            egui::pos2(rect.left() + pad, rect.center().y - g.size().y / 2.0),
            g,
            t.accent,
        );
    }
    let resp = resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("最强归属房间，点击在「房间」页签中查看");
    if resp.clicked() {
        cmds.push(Cmd::ShowRooms(data.refno));
    }
}

/// refno 芯片：高 20、bg-input 底、11 等宽次级色。设计稿把 refno 放在头部，
/// 所以通用属性组里不再重复一行。
///
/// 字走真控件而不是 `painter().galley`：refno 是这一屏最常被抄去别处（命令行、
/// 日志、工单）的一串字符，画上去的字形选不中，也就复制不走。芯片按文字宽度
/// 撑开，因此不截断——截断的 refno 抄出去是废的。
///
/// 显示用 E3D 的 `=24381/36931` 而不是 `Display` 的 `24381_36931`：后者是库键
/// 的写法，抄进 E3D 命令行不认。抄出去就能用，是这枚芯片存在的全部理由。
fn refno_chip(ui: &mut Ui, t: &Tokens, d: Density, refno: &str) {
    let pad = d.px(8.0);
    let text = RichText::new(refno)
        .font(Font::mono_meta(d))
        .color(t.text_secondary);
    let width = ui
        .painter()
        .layout_no_wrap(refno.to_owned(), Font::mono_meta(d), t.text_secondary)
        .size()
        .x;
    let (rect, _) = ui.allocate_exact_size(vec2(width + pad * 2.0, d.px(20.0)), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius::SM), t.bg_input);
    widgets::selectable_at(ui, rect.shrink2(vec2(pad, 0.0)), text, false);
}

/// 分组头（高 30：折叠箭头 13 + 标题 11/600 + 右侧行数 10 等宽）+ 组内行。
#[allow(clippy::too_many_arguments)]
fn section(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    data: &PropsDataVm,
    title: &str,
    rows: &[&PropRowVm],
    filtering: bool,
    read_only: bool,
    toggle_pin: &mut Option<String>,
    cmds: &mut Vec<Cmd>,
) {
    let id = ui.scope_id().with(("props-sec", title));
    let mut collapsed =
        !filtering && ui.data_mut(|store| *store.get_temp_mut_or(id, title == "UDA 属性"));

    let (header, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), d.px(30.0)), Sense::hover());
    let mut rect = header;
    if header.width() >= d.px(140.) {
        rect.max.x -= d.px(30.);
        let copy = egui::Rect::from_min_max(egui::pos2(rect.right(), header.top()), header.max);
        let available = rows.iter().filter(|r| !r.restricted()).count();
        if available > 0
            && ui
                .put(copy, egui::Button::new(ph::COPY).frame(false))
                .on_hover_text(format!("复制本组「{title}」· {available} 项，排除受限字段"))
                .clicked()
        {
            ui.ctx().copy_text(group_text(rows));
        }
    }
    let resp = ui.interact(rect, id.with("toggle"), Sense::click());
    if !filtering && resp.clicked() {
        collapsed = !collapsed;
        ui.data_mut(|store| store.insert_temp(id, collapsed));
    }
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let pad = d.px(space::S3);
        let caret = if collapsed {
            ph::CARET_RIGHT
        } else {
            ph::CARET_DOWN
        };
        p.text(
            rect.left_center() + vec2(pad, 0.0),
            Align2::LEFT_CENTER,
            caret,
            FontId::proportional(d.px(13.0)),
            t.text_muted,
        );
        p.text(
            rect.left_center() + vec2(pad + d.px(13.0 + 6.0), 0.0),
            Align2::LEFT_CENTER,
            title,
            Font::meta_strong(d),
            t.text_secondary,
        );
        p.text(
            rect.right_center() - vec2(pad, 0.0),
            Align2::RIGHT_CENTER,
            rows.len().to_string(),
            FontId::monospace(d.px(10.0)),
            t.text_muted,
        );
    }
    if !filtering {
        resp.on_hover_cursor(CursorIcon::PointingHand);
    }

    if !collapsed {
        for (i, row) in rows.iter().enumerate() {
            ui.push_id((&row.attr, data.refno), |ui| {
                let pinned = title == "常用字段";
                let width = ui.available_width();
                let tools = d.px(25.);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.;
                    ui.vertical(|ui| {
                        ui.set_width((width - tools).max(1.));
                        if read_only || !row.can_edit() {
                            readonly_row(ui, t, d, row, i % 2 == 0, cmds);
                        } else {
                            prop_row(ui, t, d, data, row, i % 2 == 0, cmds);
                        }
                    });
                    let pin = ui.add_sized(
                        [tools, d.row_h()],
                        egui::Button::new(RichText::new(ph::STAR).color(if pinned {
                            t.warn
                        } else {
                            t.text_muted
                        }))
                        .frame(false),
                    );
                    if pin
                        .on_hover_text(if pinned {
                            "取消置顶"
                        } else {
                            "置顶到常用字段"
                        })
                        .clicked()
                    {
                        *toggle_pin = Some(row.attr.clone());
                    }
                });
            });
        }
    }
}

/// 一行属性：只读的走绘制型 `prop_row_ui`，可编辑的走容器型 `prop_row_edit`
/// 并在值区放控件。两者共用组件层的键列宽，值列落在同一条竖线上。
// Egui normally clears focus before the viewport can tell who owns Escape.
fn spreadsheet_cell(value: &str) -> String {
    let clean = value.replace(['\r', '\n', '\t'], " ");
    let trimmed = clean.trim_start();
    let is_number = trimmed.parse::<f64>().is_ok_and(f64::is_finite);
    let formula = trimmed.starts_with(['=', '@', '+', '-']) && !is_number;
    let identifier = trimmed.starts_with('0')
        && trimmed.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
        || (trimmed.len() > 15 && trimmed.bytes().all(|b| b.is_ascii_digit()));
    if formula || identifier {
        format!("'{clean}")
    } else {
        clean
    }
}

fn group_text(rows: &[&PropRowVm]) -> String {
    rows.iter()
        .filter(|r| !r.restricted())
        .map(|row| {
            format!(
                "{}\t{}",
                spreadsheet_cell(&row.key),
                spreadsheet_cell(&row.value)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn reference(value: &str) -> Option<crate::RefU64> {
    let raw = value.trim().strip_prefix('=').unwrap_or(value.trim());
    let (db, item) = raw.split_once('/')?;
    if ![db, item]
        .into_iter()
        .all(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let (db, item) = (db.parse::<u32>().ok()?, item.parse::<u32>().ok()?);
    (db > 0 && item > 0).then(|| crate::RefU64::from_two_nums(db, item))
}

fn quantity(value: &str) -> Option<(&str, &str)> {
    let value = value.trim();
    let (number, unit) = value.split_once(char::is_whitespace)?;
    let unit = unit.trim();
    if !matches!(
        unit,
        "mm" | "cm" | "m" | "kg" | "MPa" | "kPa" | "Pa" | "°" | "°C" | "m²" | "m³" | "%"
    ) {
        return None;
    }
    number
        .parse::<f64>()
        .ok()?
        .is_finite()
        .then_some((number, unit))
}

#[test]
fn table_export_sanitizes_cells_preserves_ids_and_omits_secrets() {
    let row = |attr: &str, value: &str| PropRowVm {
        key: attr.into(),
        attr: attr.into(),
        value: value.into(),
        kind: PropKind::Text,
        muted: false,
    };
    let secret = row(":PASSWORD", "confidential");
    assert!(!matches_field(&secret, "confidential") && !secret.can_edit());
    assert_eq!(
        group_text(&[
            &row("标识", "0012"),
            &secret,
            &row("备注", " =A1\t\n"),
            &row("温度", "-2.50")
        ]),
        "标识\t'0012\n备注\t' =A1  \n温度\t-2.50"
    );
    assert!(reference("=24384/23225").is_some());
    for s in ["0/0", "1/2/3", "a1/2", "=1/2+3", "3.0"] {
        assert!(reference(s).is_none());
    }
    assert_eq!(quantity("2.50 mm"), Some(("2.50", "mm")));
    assert!(quantity("NaN mm").is_none() && quantity("42 xyz").is_none());
}

fn editor_keys() -> egui::EventFilter {
    egui::EventFilter {
        escape: true,
        horizontal_arrows: true,
        vertical_arrows: true,
        ..Default::default()
    }
}

fn readonly_row(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    row: &PropRowVm,
    zebra: bool,
    cmds: &mut Vec<Cmd>,
) {
    let restricted = row.restricted();
    let key = format!("{} {}", ph::LOCK_SIMPLE, row.key);
    let text = if restricted {
        "无权限"
    } else if row.muted || row.value.trim().is_empty() {
        "未设置"
    } else {
        row.value.as_str()
    };
    let target = (row.kind == PropKind::ReadOnly)
        .then(|| reference(text))
        .flatten();
    if let Some(target) = target {
        prop_row_edit(ui, t, d, &key, 0, zebra, |ui| {
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(format!("{} {text}", ph::ARROW_RIGHT)).color(t.accent),
                    )
                    .frame(false)
                    .truncate(),
                )
                .on_hover_text(format!("查看引用对象 {text}，将切换选择"))
                .clicked()
            {
                cmds.push(Cmd::InspectReference(target));
            }
            if ui.button(ph::COPY).on_hover_text("复制原参考号").clicked() {
                ui.ctx().copy_text(text.to_owned());
            }
        });
    } else if let Some((number, unit)) = quantity(text) {
        prop_row_edit(ui, t, d, &key, 0, zebra, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_sized(
                    [d.px(42.), d.row_h()],
                    egui::Label::new(RichText::new(unit).color(t.text_muted)),
                );
                ui.add(
                    egui::Label::new(RichText::new(number).font(Font::mono(d)))
                        .truncate()
                        .sense(Sense::click()),
                )
                .on_hover_text(text)
                .context_menu(|ui| {
                    for (label, value) in [("复制数值", number), ("复制带单位文本", text)]
                    {
                        if ui.button(label).clicked() {
                            ui.ctx().copy_text(value.to_owned());
                            ui.close();
                        }
                    }
                });
            });
        });
    } else {
        let response = prop_row_ui(
            ui,
            t,
            d,
            PropRow {
                key: &key,
                value: text,
                mono: true,
                zebra,
                muted: row.muted || restricted,
            },
        );
        if restricted {
            response.on_hover_text("受限字段，不可复制");
        } else {
            response
                .on_hover_text(format!("{} · 只读\n{text}", row.attr))
                .context_menu(|ui| {
                    if ui.button("复制原值").clicked() {
                        ui.ctx().copy_text(row.value.clone());
                        ui.close();
                    }
                });
        }
    }
}

fn prop_row(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    data: &PropsDataVm,
    row: &PropRowVm,
    zebra: bool,
    cmds: &mut Vec<Cmd>,
) {
    if !row.can_edit() {
        readonly_row(ui, t, d, row, zebra, cmds);
        return;
    }

    let id = egui::Id::unique("prop-edit").with((data.refno, &row.attr));
    let mut invalid = false;
    let mut edited: Option<String> = None;
    prop_row_edit(ui, t, d, &row.key, 0, zebra, |ui| {
        if row.kind == PropKind::Bool {
            let mut on = row.value == "true";
            if ui.add(toggle(t, d, &mut on)).changed() {
                edited = Some(if on { "true" } else { "false" }.to_owned());
            }
            return;
        }

        let mut text = ui
            .data_mut(|m| m.get_temp::<String>(id))
            .unwrap_or_else(|| row.value.clone());
        let bad = text != row.value && !valid(row.kind, &text);
        // 输入框整体左移一个内边距，让框内文字而不是框的边缘落在值列竖线上：
        // 面板里只读行占多数，眼睛跟的是值本身，框边对齐反而看着是错开的。
        let inset = d.px(6.0);
        let vr = ui.max_rect();
        let h = d.px(20.0);
        let w = (vr.width() - d.px(12.0) + inset).max(d.px(40.0));
        let rect = egui::Rect::from_min_size(
            egui::pos2(vr.left() - inset, vr.center().y - h / 2.0),
            vec2(w, h),
        );
        let resp = ui.put(
            rect,
            TextEdit::singleline(&mut text)
                .id(id)
                .event_filter(editor_keys())
                .font(Font::mono(d))
                .align(if matches!(row.kind, PropKind::Int | PropKind::Real) {
                    Align2::RIGHT_CENTER
                } else {
                    Align2::LEFT_CENTER
                })
                .margin(Margin::symmetric(inset as i8, d.px(2.0) as i8))
                .background_color(t.bg_input)
                .text_color(if bad { t.danger } else { t.text_primary }),
        );
        if !ui.is_enabled() {
            return;
        }
        let cancel = ui.memory(|m| m.had_focus_last_frame(id) || m.has_focus(id))
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if cancel {
            ui.memory_mut(|m| m.surrender_focus(id));
            ui.data_mut(|m| m.remove_temp::<String>(id));
            ui.ctx().request_repaint();
            return;
        }
        invalid = text != row.value && !valid(row.kind, &text);
        if invalid {
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                resp.request_focus();
            }
            ui.painter().rect_stroke(
                resp.rect,
                CornerRadius::same(radius::SM),
                Stroke::new(1., t.danger),
                egui::StrokeKind::Inside,
            );
        }
        if resp.changed() {
            ui.data_mut(|m| m.insert_temp(id, text.clone()));
        }
        // lost_focus can be true on two consecutive frames. Only a live draft
        // can commit, and parsing is based on the text from this frame.
        if resp.lost_focus()
            && !invalid
            && ui.data_mut(|m| m.remove_temp::<String>(id)).is_some()
            && text != row.value
        {
            edited = Some(text);
        }
    });
    if invalid {
        ui.horizontal_wrapped(|ui| {
            ui.add_space(d.px(8.));
            let hint = if row.kind == PropKind::Int {
                "请输入整数"
            } else {
                "请输入有限数值"
            };
            ui.label(RichText::new(hint).font(Font::meta(d)).color(t.danger));
            if ui
                .small_button("撤销")
                .on_hover_text("恢复原值  Esc")
                .clicked()
            {
                ui.data_mut(|m| m.remove_temp::<String>(id));
                ui.ctx().request_repaint();
            }
        });
    }
    if let Some(value) = edited {
        cmds.push(Cmd::EditAttr {
            refno: data.refno,
            attr: row.attr.clone(),
            value,
        });
    }
}

/// 数值列的输入校验。旧壳用 `DragValue` 天然进不去非法值，换成文本框后这道
/// 校验就是「异常值有明确显示」的落点：解析不了的当场标红且不提交。
fn valid(kind: PropKind, text: &str) -> bool {
    match kind {
        PropKind::Int => text.trim().parse::<i64>().is_ok(),
        PropKind::Real => text.trim().parse::<f64>().is_ok_and(f64::is_finite),
        _ => true,
    }
}

/// 属性区的三态提示（未选中 / 加载中 / 失败）。返回值是「重试」是否被点。
fn note(ui: &mut Ui, t: &Tokens, d: Density, state: PaneState, icon: &str, text: &str) -> bool {
    widgets::pane_note(
        ui,
        t,
        d,
        PaneNote {
            state,
            icon,
            text,
            detail: None,
            retry: state == PaneState::Error,
        },
    )
}

#[test]
fn property_search_matches_display_name_attribute_and_value_and_excludes_bad_numbers() {
    let row = PropRowVm {
        attr: "DESIGN_TEMP".into(),
        key: "设计温度".into(),
        value: "90 C".into(),
        kind: PropKind::ReadOnly,
        muted: false,
    };
    for term in ["", "温度", "temp", "90 c"] {
        assert!(matches_field(&row, term));
    }
    assert!(!matches_field(&row, "pipe"));
    for value in ["NaN", "inf", "1e999", "-", ""] {
        assert!(!valid(PropKind::Real, value));
    }
    assert!(valid(PropKind::Real, "-0.25"));
    assert!(!valid(PropKind::Int, "-0.25"));
}

#[test]
fn numeric_editor_preserves_invalid_input_until_escape_and_commits_valid_input_once() {
    use egui::{Event, Key, Modifiers, Pos2, Rect};

    let ctx = egui::Context::default();
    let data = PropsDataVm::default();
    let row = PropRowVm {
        attr: "BORE".into(),
        key: "管径".into(),
        value: "2".into(),
        kind: PropKind::Real,
        muted: false,
    };
    let id = egui::Id::unique("prop-edit").with((data.refno, &row.attr));
    let draft = || ctx.data_mut(|m| m.get_temp::<String>(id));
    let key = |key, pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let render = |events| {
        let mut cmds = Vec::new();
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(320., 160.));
        ctx.begin_pass(egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        });
        egui::Area::new(egui::Id::unique("test-prop-row"))
            .fixed_pos(screen.min)
            .show(&ctx, |ui| {
                ui.set_min_size(screen.size());
                ui.set_max_size(screen.size());
                prop_row(
                    ui,
                    &Tokens::light(),
                    Density::Standard,
                    &data,
                    &row,
                    false,
                    &mut cmds,
                );
            });
        ctx.end_pass().textures_delta.clear();
        cmds
    };
    let focus = || {
        ctx.memory_mut(|m| m.request_focus(id));
        assert!(render(vec![]).is_empty());
    };
    assert!(render(vec![]).is_empty());
    focus();
    assert!(render(vec![Event::Text("x".into())]).is_empty());
    assert!(render(vec![key(Key::Enter, true)]).is_empty());
    assert!(render(vec![key(Key::Enter, false)]).is_empty());
    assert!(draft().unwrap().contains('x'));
    assert!(render(vec![key(Key::Escape, true)]).is_empty());
    assert!(render(vec![key(Key::Escape, false)]).is_empty());
    assert_eq!(draft(), None);

    focus();
    assert!(render(vec![Event::Text("4".into())]).is_empty());
    let expected = draft().unwrap();
    assert!(expected.contains('4'));
    let cmds = render(vec![key(Key::Enter, true)]);
    assert!(
        matches!(cmds.as_slice(), [Cmd::EditAttr { refno, attr, value }]
        if *refno == data.refno && attr == "BORE" && *value == expected)
    );
    assert!(render(vec![key(Key::Enter, false)]).is_empty());
    assert!(render(vec![]).is_empty());
    assert_eq!(draft(), None);
}
