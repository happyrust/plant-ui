use super::*;
use crate::style::tokens::Tokens;

fn difference_color(ui: &Ui, difference: Difference) -> Color32 {
    let theme = Tokens::of(ui.visuals().dark_mode).workbench();
    match difference {
        Difference::Same => theme.text_secondary,
        Difference::Added => theme.success,
        Difference::Deleted => theme.danger,
        Difference::Modified => theme.warn,
    }
}

mod inline;
mod presentation;
mod range_picker;
use crate::{Cmd, settings::ReadFaceKind, vm::WorkbenchVm};
use egui::{Align, Color32, Layout, RichText, ScrollArea, Sense, Stroke, Ui, vec2};

const KINDS: [(&str, &str); 8] = [
    ("", "全部变更"),
    ("added", "新增"),
    ("deleted", "删除"),
    ("modified", "修改"),
    ("reparented", "改挂"),
    ("entered", "迁入"),
    ("left", "迁出"),
    ("metadata", "仅属性"),
];
fn label(kind: &str) -> &str {
    match kind {
        "created" | "delivery" => "新增",
        "tombstone" => "删除",
        "mesh" => "几何变化",
        "placement" => "位置变化",
        "unchanged" => "未变化",
        "noop" => "记录变化",
        _ => KINDS.iter().find(|v| v.0 == kind).map_or(kind, |v| v.1),
    }
}
fn field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> bool {
    let r = ui.add(
        egui::TextEdit::singleline(text)
            .desired_width(width)
            .hint_text(hint),
    );
    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}
/// Shared by the top bar and the context menu. The clicked node takes precedence over selection.
pub fn version_menu(
    ui: &mut Ui,
    vm: &WorkbenchVm,
    node: Option<aios_core::RefU64>,
    cmds: &mut Vec<Cmd>,
) {
    let service = vm.access_point.read_face == ReadFaceKind::Service;
    ui.set_min_width(195.);
    let key = ui.scope_id().with("version-ref");
    let mut input = ui.data(|d| d.get_temp::<String>(key)).unwrap_or_default();
    let id = if let Some(id) = node.filter(|id| id.is_valid()) {
        ui.weak(format!("当前节点  {}", id.to_e3d_id()));
        Some(id)
    } else {
        let edit = ui.add(
            egui::TextEdit::singleline(&mut input)
                .desired_width(194.)
                .hint_text("输入参考号，如 24384_22399"),
        );
        targets::mark(ui.ctx(), || "versions-input".into(), edit.rect);
        let id = Id::parse(&input).ok().map(Id::reference);
        ui.data_mut(|d| d.insert_temp(key, input));
        id
    };
    ui.separator();
    if !service {
        ui.weak("请在设置中切换到服务供数");
    } else if id.is_none() {
        ui.weak("请选择节点或输入有效参考号");
    }
    let choices = [
        (
            "全部历史记录",
            "查看节点及所有子节点的保存记录",
            id.map(|v| Cmd::OpenHistory(v, true)),
        ),
        (
            "播放生长动画",
            "从空场开始，按时间范围播放",
            id.map(Cmd::PlayHistory),
        ),
        (
            "版本对比",
            "选择两次保存进行对比",
            id.map(|v| Cmd::OpenHistory(v, false)),
        ),
    ];
    for ((name, hint, command), key) in
        choices
            .into_iter()
            .zip(["versions-records", "versions-play", "versions-compare"])
    {
        let option = ui
            .add_enabled(
                service && command.is_some(),
                egui::Button::new(name).min_size(vec2(185., 28.)),
            )
            .on_hover_text(hint);
        targets::mark(ui.ctx(), || key.into(), option.rect);
        if option.clicked()
            && let Some(command) = command
        {
            cmds.push(command);
            ui.close();
        }
    }
}

pub fn entry(ui: &mut Ui, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    let mut input = ui
        .data(|d| d.get_temp::<String>(ui.scope_id().with("history-id")))
        .unwrap_or_default();
    let ok = vm.access_point.read_face == ReadFaceKind::Service;
    ui.horizontal_wrapped(|ui| {
        ui.strong("版本管理");
        let submitted = field(ui, &mut input, "输入参考号，或选择模型树节点", 210.);
        let id = if input.trim().is_empty() {
            vm.selection.primary()
        } else {
            Id::parse(&input).ok().map(Id::reference)
        };
        ui.add_enabled_ui(ok && id.is_some(), |ui| {
            for (name, replay) in [("全部历史记录", true), ("版本对比", false)] {
                if (ui.button(name).clicked() || submitted && replay)
                    && let Some(id) = id
                {
                    cmds.push(Cmd::OpenHistory(id, replay));
                }
            }
            if ui.button("播放生长动画").clicked()
                && let Some(id) = id
            {
                cmds.push(Cmd::PlayHistory(id));
            }
        });
        if !input.trim().is_empty() && id.is_none() {
            ui.colored_label(ui.visuals().error_fg_color, "参考号格式应为 24384_22399");
        }
    });
    ui.data_mut(|d| d.insert_temp(ui.scope_id().with("history-id"), input));
    if !ok {
        ui.label("版本功能仅支持服务供数，请在设置中切换供数模式。");
    } else if let Some(id) = vm.selection.primary() {
        ui.label(format!(
            "当前节点 {} · 查询保存历史、对比属性与三维模型",
            id.to_e3d_id()
        ));
    } else {
        ui.weak("可从模型树右键打开任意节点，或在这里输入参考号。");
    }
}

pub fn show(ui: &mut Ui, s: &mut Studio) -> Vec<Action> {
    inline::show(ui, s)
}
fn short_time(stamp: Option<&str>) -> String {
    super::range::clock_text(stamp)
}
fn tree(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    if let Some(sc) = &s.scene {
        let frame = sc.frame(s.view.side);
        let side = if sc.a.is_some() {
            s.view.side.label()
        } else {
            ""
        };
        ui.weak(format!(
            "{side} 保存 #{}  ·  {} 项",
            frame.sesno(),
            frame.tree.total
        ));
    }
    ui.horizontal(|ui| {
        if field(
            ui,
            &mut s.tree_input,
            "名称、类型、参考号",
            (ui.available_width() - 62.).max(60.),
        ) || ui.button("搜索").clicked()
        {
            out.push(Action::SearchTree(s.tree_input.clone()))
        }
    });
    let Some(sc) = s.scene.as_ref() else {
        ui.weak("选择时间轴上的保存，查看当时的层级。");
        return;
    };
    let frame = sc.frame(s.view.side);
    if frame.tree.partial {
        ui.weak("按需展开 · 搜索时读取完整层级");
    }
    if !frame.manifest.exists {
        ui.label("此时节点不存在");
        return;
    }
    let tree = &frame.tree;
    let mut area = ScrollArea::both()
        .id_salt(("history-tree", s.view.side))
        .auto_shrink([false, false]);
    if let Some(id) = s.presentation.scroll_to.take()
        && let Some(i) = s.tree_rows.iter().position(|v| v.0 == id)
    {
        let y = (24. + ui.spacing().item_spacing.y) * i as f32;
        area = area.vertical_scroll_offset((y - ui.available_height() * 0.45).max(0.));
    }
    area.show_rows(ui, 24., s.tree_rows.len(), |ui, range| {
        for i in range {
            let (id, depth) = s.tree_rows[i];
            let Some(n) = tree.nodes.get(&id) else {
                continue;
            };
            ui.push_id(id, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space((depth.min(18) * 12) as f32);
                    if n.has_children || tree.children.contains_key(&id) {
                        if ui
                            .small_button(
                                if s.pos.expanded.contains(&id)
                                    || s.presentation.revealed.contains(&id)
                                {
                                    "−"
                                } else {
                                    "+"
                                },
                            )
                            .clicked()
                        {
                            out.push(Action::Expand(id))
                        }
                    } else {
                        ui.add_space(18.)
                    }
                    let name = n.name.as_deref().unwrap_or("");
                    let mut title = RichText::new(format!(
                        "{} {}",
                        n.noun,
                        if name.is_empty() {
                            id.to_string()
                        } else {
                            name.to_owned()
                        }
                    ));
                    if !s.view.hide_changes
                        && let Some(c) = s.inline.change_index.get(&id)
                    {
                        title = title.color(presentation::color(ui, c));
                    }
                    if let Some(d) = sc.diff.get(&id)
                        && *d != Difference::Same
                    {
                        title = title.color(difference_color(ui, *d));
                    }
                    let r = ui
                        .selectable_label(s.view.selected == Some(id), title)
                        .on_hover_text(format!("{id} · 双击定位 · 右键查看子树历史"));
                    s.inline.mark(format!("node-{id}"), r.rect);
                    if r.clicked() {
                        out.push(Action::Select(s.view.side, id))
                    }
                    if r.double_clicked() {
                        s.view.controls.focus = Some(id);
                    }
                    if id != frame.manifest.root {
                        r.context_menu(|ui| {
                            if ui.button("查看该节点历史").clicked() {
                                out.push(Action::Drill(id));
                                ui.close();
                            }
                        });
                    }
                })
            });
        }
    });
}

fn compare_details(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut s.tab, Tab::Model, "模型差异");
        ui.selectable_value(&mut s.tab, Tab::Attributes, "属性");
    });
    ScrollArea::vertical()
        .id_salt(("history-inspector", s.tab as u8))
        .show(ui, |ui| {
            if s.tab == Tab::Model {
                if let Some(summary) = &s.summary {
                    ui.strong(format!(
                        "A {} → B {} · 变化单元 {}/{}",
                        summary.a, summary.b, summary.units.changed, summary.units.total
                    ));
                    for message in &summary.warnings {
                        ui.label(message);
                    }
                    if !summary.units.complete {
                        ui.label("历史范围不完整，结果仅覆盖已返回的单元");
                    }
                    let changed = summary.changed_units();
                    if changed.is_empty() && s.timeline.as_ref().is_none_or(|t| t.unit.is_none()) {
                        ui.weak("此范围没有可对比的几何变化，可展开下方构件查看属性。");
                    } else if ui.button("三维对比全部变化单元").clicked() {
                        out.push(Action::Render(changed))
                    }
                    for (i, g) in summary.groups.iter().enumerate() {
                        ui.push_id(i, |ui| {
                            let name = g
                                .unit_name
                                .clone()
                                .or_else(|| g.unit_root.map(|id| id.to_string()))
                                .unwrap_or_else(|| "无交付单元".into());
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(format!(
                                    "{name}  +{}  −{}  修改 {}",
                                    g.counts.added, g.counts.deleted, g.counts.modified
                                ));
                                if let Some(id) = g.unit_root
                                    && g.geometry_changed
                                    && ui.small_button("三维对比").clicked()
                                {
                                    out.push(Action::Render(vec![id]))
                                }
                            });
                            ui.collapsing(format!("查看构件（{}）", g.rows.len()), |ui| {
                                for row in &g.rows {
                                    if ui
                                        .link(format!(
                                            "{}  {}  {}",
                                            label(&row.status),
                                            row.noun.as_deref().unwrap_or(""),
                                            row.refno
                                        ))
                                        .clicked()
                                    {
                                        out.push(Action::Inspect(row.refno))
                                    }
                                }
                                if g.rows_truncated > 0 {
                                    ui.label(format!("服务端另有 {} 条未展开", g.rows_truncated));
                                }
                            });
                        });
                    }
                } else {
                    ui.label("选择 A 和 B 后点击「对比」，先查看差异摘要。");
                }
                if let Some(scene) = &s.scene
                    && scene.a.is_some()
                {
                    ui.separator();
                    ui.checkbox(&mut s.show_same, "清单包含未变化构件");
                    for (&id, &d) in &scene.diff {
                        if d == Difference::Same && !s.show_same {
                            continue;
                        }
                        if ui
                            .selectable_label(
                                s.view.selected == Some(id),
                                RichText::new(format!("{}   {id}", d.text()))
                                    .color(difference_color(ui, d)),
                            )
                            .clicked()
                        {
                            let side = if d == Difference::Deleted {
                                Side::A
                            } else {
                                Side::B
                            };
                            out.push(Action::Select(side, id));
                        }
                    }
                }
            } else {
                if let Some((id, d)) = &s.delta {
                    ui.strong(format!("属性前后值 · {id}"));
                    delta(ui, d);
                }
                if let Some(p) = &s.props {
                    ui.strong(format!(
                        "{} · {} · 库 {} · 保存 {}",
                        s.view.side.label(),
                        p.refno,
                        p.dbnum,
                        p.sesno
                    ));
                    if !p.exists {
                        ui.label("该节点在此时不存在");
                    }
                    if p.complete == Some(false) {
                        ui.label("部分属性尚未解析");
                    }
                    if s.timeline.as_ref().is_some_and(|t| t.root != p.refno)
                        && ui.button("查看此构件完整历史").clicked()
                    {
                        out.push(Action::Drill(p.refno))
                    }
                    for a in &p.attributes {
                        ui.horizontal_wrapped(|ui| {
                            ui.weak(&a.name);
                            ui.label(if a.is_unset { "未设置" } else { &a.display });
                        });
                    }
                } else if s.delta.is_none() {
                    ui.label("在历史树或三维中选择构件查看对应会话的只读属性。");
                }
            }
        });
}
fn id_text(id: Option<Id>) -> String {
    id.map_or_else(|| "—".into(), |id| id.to_string())
}
fn delta(ui: &mut Ui, d: &Delta) {
    if let Some(msg) = &d.attributes_unavailable {
        ui.label(msg);
    }
    if let Some([a, b]) = d.owner {
        ui.label(format!("归属  {a} → {b}"));
    }
    if let Some(m) = &d.members {
        for id in &m.added {
            ui.label(format!("新增成员 {id}"));
        }
        for id in &m.removed {
            ui.label(format!("移除成员 {id}"));
        }
        if m.reordered {
            ui.label("成员顺序改变");
        }
    }
    if d.changes.is_empty() {
        ui.weak("无标量属性变化");
    }
    for f in &d.changes {
        ui.strong(&f.name);
        ui.label(format!(
            "{}  →  {}",
            f.before.as_deref().unwrap_or("未设置"),
            f.after.as_deref().unwrap_or("未设置")
        ));
        ui.separator();
    }
}

fn pins(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    ui.horizontal_wrapped(|ui| {
        for side in [Side::A, Side::B] {
            if ui
                .add_enabled(
                    s.pos.cursor.is_some(),
                    egui::Button::new(format!("设为 {}", side.label())),
                )
                .clicked()
                && let Some(at) = s.pos.cursor
            {
                out.push(Action::Pin(side, at))
            }
            let input = &mut s.manual[side.index()];
            if ui
                .add(
                    egui::TextEdit::singleline(input)
                        .desired_width(52.)
                        .hint_text("会话号"),
                )
                .changed()
            {
                let pin = input.trim().parse().ok().filter(|v| *v > 0);
                if side == Side::A {
                    s.pos.a = pin
                } else {
                    s.pos.b = pin
                }
                out.push(Action::ResetPair);
            }
        }
        let compare = ui.add_enabled(
            s.pair().is_some() && !s.playback.loading(),
            egui::Button::new("对比"),
        );
        s.inline.mark("compare", compare.rect);
        if compare.clicked() {
            out.push(Action::Compare)
        }
        if field(ui, &mut s.time_input, "YYYY-MM-DD HH:mm:ss", 170.)
            || ui.button("时间定位").clicked()
        {
            out.push(Action::Resolve(s.time_input.trim().into()))
        }
    });
}
