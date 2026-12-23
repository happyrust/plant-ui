use super::*;
use crate::style::tokens::Tokens;

/// The 3D render target has a fixed dark background, even in a light workbench.
/// Text and change labels outside the viewport follow the user's theme.
const VIEW: Tokens = Tokens::dark().workbench();

fn difference_color(ui: &Ui, difference: Difference) -> Color32 {
    let theme = Tokens::of(ui.visuals().dark_mode).workbench();
    match difference {
        Difference::Same => theme.text_secondary,
        Difference::Added => theme.success,
        Difference::Deleted => theme.danger,
        Difference::Modified => theme.warn,
    }
}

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
        ui.add(
            egui::TextEdit::singleline(&mut input)
                .desired_width(194.)
                .hint_text("输入参考号，如 24384_22399"),
        );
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
    for (name, hint, command) in choices {
        if ui
            .add_enabled(
                service && command.is_some(),
                egui::Button::new(name).min_size(vec2(185., 28.)),
            )
            .on_hover_text(hint)
            .clicked()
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
    if s.presentation.enabled {
        return presentation::show(ui, s);
    }
    let mut out = Vec::new();
    let area = ui.available_rect_before_wrap();
    ui.painter().rect_filled(area, 0., ui.visuals().panel_fill);
    ui.spacing_mut().item_spacing = vec2(6., 5.);
    ui.horizontal_wrapped(|ui| {
        ui.heading("版本管理");
        if s.can_back && ui.button("返回上级").clicked() {
            out.push(Action::Back)
        }
        if s.can_return && ui.button("返回回放").clicked() {
            out.push(Action::Return)
        }
        let go = field(ui, &mut s.input, "参考号", 112.);
        if go || ui.button("查询").clicked() {
            out.push(Action::Open(
                s.input.clone(),
                s.pos.replay.then_some(Scope::Subtree),
                s.pos.replay,
            ));
        }
        if let Some(t) = &s.timeline {
            ui.strong(format!("{}  ·  库 {}", t.noun, t.db));
            for (scope, text) in [(Scope::Own, "仅自身"), (Scope::Subtree, "所有子节点")] {
                if ui.selectable_label(t.scope == scope, text).clicked() && t.scope != scope {
                    out.push(Action::Open(t.root.to_string(), Some(scope), s.pos.replay));
                }
            }
            if ui
                .button("播放生长动画")
                .on_hover_text("按选定时间范围播放，包含首次保存时从空场开始")
                .clicked()
            {
                out.push(Action::FromStart);
            }
            if ui.button("复制链接").clicked() {
                out.push(Action::Share)
            }
        }
        if let Some(t) = &s.timeline
            && let Some(at) = s.pos.cursor
            && let Some(row) = t.saves.iter().find(|v| v.sesno == at)
        {
            ui.weak(format!(
                "保存 {at}  ·  {}  ·  {}",
                short_time(row.session_time.as_deref()),
                row.user
            ));
        }
        range_picker::button(ui, s, &mut out);
        if ui.button("退出历史模式").clicked() {
            out.push(Action::Close)
        }
    });
    range_picker::show(ui, s, &mut out);
    if let Some(err) = &s.error {
        ui.horizontal_wrapped(|ui| {
            if ui.button("重试").clicked() {
                out.push(Action::Retry)
            }
            ui.add(
                egui::Label::new(RichText::new(err).color(ui.visuals().error_fg_color)).truncate(),
            )
            .on_hover_text(err);
            if ui.button("重新查询").clicked() {
                out.push(Action::Open(s.pos.root.clone(), s.pos.scope, s.pos.replay))
            }
        });
    }
    if !s.notice.is_empty() {
        ui.weak(&s.notice);
    }
    if let Some(count) = s.confirm {
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("将加载 {count} 个历史单元，可能需要较长时间"));
            if ui.button("全部加载").clicked() {
                out.push(Action::Confirm(false))
            }
            if s.confirm_pair && count > 20 && ui.button("仅加载变化最大的 20 个").clicked()
            {
                out.push(Action::Confirm(true))
            }
            if ui.button("取消").clicked() {
                out.push(Action::Cancel)
            }
        });
    }
    ui.separator();
    let h = ui.available_height();
    let narrow = ui.available_width() < 900.;
    if narrow {
        ui.horizontal(|ui| {
            for (i, text) in ["模型", "历史树", "变更与属性"].iter().enumerate() {
                ui.selectable_value(&mut s.side_tab, i, *text);
            }
        });
    }
    let body = (ui.available_height()
        - if ui.available_width() < 590. {
            230.
        } else if narrow {
            188.
        } else {
            138.
        })
    .max(80.);
    let width = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(width, body), Sense::hover());
    let side_tab = s.side_tab;
    let mut zone = |a: f32, b: f32, draw: fn(&mut Ui, &mut Studio, &mut Vec<Action>)| {
        let rect =
            egui::Rect::from_min_max(r.left_top() + vec2(a, 0.), r.left_bottom() + vec2(b, 0.));
        let mut sub = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::top_down(Align::Min))
                .id_salt(("zone", a.to_bits())),
        );
        sub.set_clip_rect(rect.intersect(ui.clip_rect()));
        draw(&mut sub, s, &mut out);
    };
    if narrow {
        zone(
            0.,
            width,
            match side_tab {
                1 => tree,
                2 => inspector,
                _ => viewport,
            },
        );
    } else {
        let left = (width * 0.21).clamp(200., 340.);
        let right = (width * 0.28).clamp(295., 470.);
        zone(0., left - 4., tree);
        zone(left, width - right - 6., viewport);
        zone(width - right, width, inspector);
    }
    ui.separator();
    ScrollArea::vertical()
        .id_salt("history-controls")
        .max_height(h)
        .show(ui, |ui| timeline(ui, s, &mut out));
    out
}
fn short_time(stamp: Option<&str>) -> String {
    super::range::clock_text(stamp)
}
fn tree(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.strong(if s.scene.as_ref().is_some_and(|v| v.a.is_some()) {
            "差异树"
        } else {
            "历史模型树"
        });
        if let Some(sc) = &s.scene {
            let frame = sc.frame(s.view.side);
            ui.weak(format!("{} · {} 项", frame.sesno(), frame.tree.total));
        }
    });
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
    if s.presentation.enabled
        && let Some(id) = s.presentation.scroll_to.take()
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
                                    || (s.presentation.enabled
                                        && s.presentation.revealed.contains(&id))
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
                    if s.presentation.enabled
                        && s.view
                            .status
                            .groups
                            .get(s.presentation.group)
                            .is_some_and(|g| g.nodes.contains(&id) || g.unit == id)
                    {
                        title = title.color(VIEW.success);
                    }
                    if let Some(d) = sc.diff.get(&id)
                        && *d != Difference::Same
                    {
                        title = title.color(difference_color(ui, *d));
                    }
                    let r = ui
                        .selectable_label(s.view.selected == Some(id), title)
                        .on_hover_text(format!("{id} · 双击定位 · 右键查看子树历史"));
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
fn viewport(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    let compare = s.scene.as_ref().is_some_and(|sc| sc.a.is_some());
    ui.horizontal_wrapped(|ui| {
        if compare {
            for side in [Side::A, Side::B] {
                if ui
                    .selectable_label(!s.view.split && s.view.side == side, side.label())
                    .clicked()
                {
                    s.view.split = false;
                    s.view.side = side;
                    s.update_tree();
                    if let Some(id) = s.view.selected {
                        out.push(Action::Select(side, id))
                    }
                }
            }
            ui.selectable_value(&mut s.view.split, true, "双视口");
            ui.checkbox(&mut s.view.diff_only, "只看差异");
            if ui.button("刷新环境").clicked() {
                out.push(Action::RefreshEnvironment)
            }
        }
        if !compare && let Some(prev) = s.changes_since {
            let [added, modified, deleted] = s.frame_changes;
            ui.weak(format!(
                "与上一帧 {prev} 比 · 新增 {added}  修改 {modified}  删除 {deleted}"
            ));
        }
        if ui.button("适合窗口").clicked() {
            s.view.controls.fit = true;
        }
        if let Some(id) = s.view.selected
            && ui.button("定位").clicked()
        {
            s.view.controls.focus = Some(id)
        }
        if s.loading || s.view.preparing {
            ui.spinner();
            if let Some(at) = s.target {
                ui.label(format!("正在读取 {at}"));
            } else {
                ui.label("正在读取保存历史…");
            }
            if s.view.preparing {
                ui.label(format!("网格 {}/{}", s.view.progress.0, s.view.progress.1));
            }
            if let Some(since) = s.submitted_at {
                let sec = since.elapsed().as_secs();
                if sec >= 2 {
                    ui.weak(format!("已用 {sec} 秒"));
                }
            }
            if ui.small_button("取消").clicked() {
                out.push(Action::Cancel)
            }
        }
    });
    if compare {
        ui.horizontal_wrapped(|ui| {
            for d in [Difference::Added, Difference::Deleted, Difference::Modified] {
                ui.colored_label(difference_color(ui, d), format!("● {}", d.text()));
            }
            ui.weak("周边为打开时的当前模型");
        });
    }
    let size = ui.available_size().max(vec2(1., 1.));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, 5., VIEW.viewport_top);
    let Some(scene) = s.scene.as_ref() else {
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            if s.loading {
                "正在准备历史数据…"
            } else {
                "点击时间轴浏览，或选择 A / B 对比"
            },
            egui::TextStyle::Body.resolve(ui.style()),
            VIEW.text_secondary,
        );
        return;
    };
    let split = compare && s.view.split;
    for side in [Side::A, Side::B] {
        if !split && side != s.view.side {
            continue;
        }
        let mut r = rect;
        if split {
            if side == Side::A {
                r.max.x = rect.center().x - 1.
            } else {
                r.min.x = rect.center().x + 1.
            }
        }
        let ppp = ui.ctx().pixels_per_point();
        s.view.controls.size = [(r.width() * ppp) as u32, (r.height() * ppp) as u32];
        if let Some(texture) = s.view.textures[side.index()] {
            egui::Image::new((texture, r.size())).paint_at(ui, r);
        }
        let frame = scene.frame(side);
        let badge = format!(
            "{}保存 {}  ·  {} 个单元",
            if compare {
                format!("{}  ", side.label())
            } else {
                String::new()
            },
            frame.sesno(),
            frame.units.len()
        );
        let p = r.left_top() + vec2(10., 9.);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(p, vec2(195f32.min(r.width() - 12.), 25.)),
            5.,
            VIEW.bg_chrome,
        );
        ui.painter().text(
            p + vec2(8., 5.),
            egui::Align2::LEFT_TOP,
            badge,
            egui::TextStyle::Body.resolve(ui.style()),
            VIEW.text_primary,
        );
        if !frame.manifest.exists || frame.objects().next().is_none() {
            ui.painter().text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                if frame.manifest.exists {
                    "此范围暂无可显示几何"
                } else {
                    "此时节点不存在"
                },
                egui::TextStyle::Body.resolve(ui.style()),
                VIEW.text_primary,
            );
        }
        let resp = ui.interact(
            r,
            ui.scope_id().with(("history-view", side)),
            Sense::click_and_drag(),
        );
        if resp.dragged() {
            let delta = ui.input(|i| i.pointer.delta());
            if resp.dragged_by(egui::PointerButton::Primary) && !ui.input(|i| i.modifiers.shift) {
                s.view.controls.drag = [delta.x, delta.y];
            } else {
                s.view.controls.pan = [delta.x, delta.y];
            }
        }
        if resp.hovered() {
            s.view.controls.zoom = ui.input(|i| i.smooth_scroll_delta.y);
        }
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            s.view.controls.pick = Some((
                side,
                [(p.x - r.left()) / r.width(), (p.y - r.top()) / r.height()],
            ));
        }
    }
}

fn inspector(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    ui.horizontal_wrapped(|ui| {
        for (tab, text) in [
            (Tab::Saves, "保存记录"),
            (Tab::Changes, "本次变更"),
            (Tab::Attributes, "属性"),
            (Tab::Model, "模型差异"),
        ] {
            if s.presentation.enabled && tab == Tab::Model {
                continue;
            }
            ui.selectable_value(&mut s.tab, tab, text);
        }
    });
    if s.busy_detail {
        ui.spinner();
    }
    if let Some(msg) = &s.detail_error {
        ui.colored_label(ui.visuals().error_fg_color, msg);
    }
    if s.tab == Tab::Saves {
        let matched = s.matched();
        ui.weak(format!("{} 次保存 · UTC", matched.len()));
        ScrollArea::vertical().id_salt("history-saves").show_rows(
            ui,
            51.,
            matched.len(),
            |ui, range| {
                for i in range {
                    let row = matched[i];
                    let at = row.sesno;
                    ui.push_id(at, |ui| {
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(
                                    s.pos.cursor == Some(at),
                                    format!("#{at}  {}", short_time(row.session_time.as_deref())),
                                )
                                .clicked()
                            {
                                out.push(Action::Seek(at))
                            }
                            for side in [Side::A, Side::B] {
                                if s.presentation.enabled {
                                    break;
                                }
                                if ui.small_button(side.label()).clicked() {
                                    out.push(Action::Pin(side, at))
                                }
                            }
                        });
                        ui.add(
                            egui::Label::new(format!(
                                "{} · {} 项  {}  {}",
                                if row.attribute_only {
                                    "仅属性"
                                } else {
                                    label(&row.impact)
                                },
                                row.changed_nodes,
                                row.user,
                                row.comment
                            ))
                            .truncate(),
                        )
                        .on_hover_text(&row.comment);
                    });
                }
            },
        );
        return;
    }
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
                            s.view.controls.focus = Some(id);
                        }
                    }
                }
            } else if s.tab == Tab::Changes {
                if let Some(scene) = &s.scene {
                    let frame = scene.frame(s.view.side);
                    ui.strong(format!(
                        "保存 {} · 变化 {} 项",
                        frame.sesno(),
                        frame.tree.changes.len()
                    ));
                    if let Some(prev) = frame.tree.previous {
                        ui.weak(format!("与库内上一次保存 {prev} 比较"));
                    }
                    if s.presentation.enabled
                        && s.changes_since.is_none()
                        && frame.tree.changes.len() > 100
                    {
                        ui.weak("初始模型已完整显示。在历史树中选择构件查看属性。");
                        return;
                    }
                    let q = s.pos.filter.trim().to_lowercase();
                    for c in &frame.tree.changes {
                        if !c.matches(&s.pos.kind, &q)
                            && !s
                                .timeline
                                .as_ref()
                                .and_then(|t| t.saves.iter().find(|v| v.sesno == frame.sesno()))
                                .is_some_and(|v| {
                                    v.change_keys
                                        .iter()
                                        .any(|k| k.refno == c.refno && k.matches(&s.pos.kind, &q))
                                })
                        {
                            continue;
                        }
                        ui.push_id(c.refno, |ui| {
                            ui.strong(format!(
                                "{} · {} {}",
                                label(&c.kind),
                                c.noun,
                                c.name.as_deref().unwrap_or("")
                            ));
                            ui.horizontal_wrapped(|ui| {
                                if ui.link(c.refno.to_string()).clicked() {
                                    out.push(Action::Select(s.view.side, c.refno))
                                }
                                if ui.small_button("前后值").clicked() {
                                    out.push(Action::Inspect(c.refno))
                                }
                                if matches!(c.kind.as_str(), "deleted" | "left")
                                    && frame.tree.previous.is_some()
                                    && ui.small_button("回到变更前").clicked()
                                {
                                    out.push(Action::Previous(c.refno))
                                }
                                if c.refno != frame.manifest.root
                                    && ui.small_button("历史").clicked()
                                {
                                    out.push(Action::Drill(c.refno))
                                }
                            });
                            if c.before_owner != c.after_owner {
                                ui.weak(format!(
                                    "归属 {} → {}",
                                    id_text(c.before_owner),
                                    id_text(c.after_owner)
                                ));
                            }
                            ui.separator();
                        });
                    }
                } else {
                    ui.label("请先选择一次保存。");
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
fn timeline(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    if let Some(t) = &s.timeline {
        for warning in &t.warnings {
            ui.label(warning);
        }
    }
    let compact = ui.available_width() < 910.;
    ui.horizontal_wrapped(|ui| {
        let at = s.pos.cursor;
        let saves = s.matched();
        let i = at.and_then(|n| saves.iter().position(|v| v.sesno == n));
        for (label, idx) in [
            ("首帧", Some(0)),
            ("上一帧", i.and_then(|v| v.checked_sub(1))),
            ("下一帧", Some(i.map_or(0, |v| v + 1))),
            ("末帧", saves.len().checked_sub(1)),
        ] {
            let to = idx.and_then(|i| saves.get(i));
            if ui
                .add_enabled(to.is_some(), egui::Button::new(label))
                .clicked()
                && let Some(save) = to
            {
                out.push(Action::Seek(save.sesno))
            }
        }
        if ui
            .add_enabled(
                !saves.is_empty(),
                egui::Button::new(if s.playing { "暂停" } else { "播放" }),
            )
            .clicked()
        {
            out.push(if s.playing {
                Action::Stop
            } else {
                Action::Play
            })
        }
        ui.strong(format!(
            "{} / {}  ·  当前 {}",
            i.map_or(0, |i| i + 1),
            saves.len(),
            at.map_or("—".into(), |n| n.to_string())
        ));
        egui::ComboBox::from_id_salt("history-speed")
            .width(54.)
            .selected_text(SPEED_NAMES[s.pos.speed])
            .show_ui(ui, |ui| {
                for (n, text) in SPEED_NAMES.iter().enumerate() {
                    ui.selectable_value(&mut s.pos.speed, n, *text);
                }
            });
        let old = s.pos.kind.clone();
        egui::ComboBox::from_id_salt("history-kind")
            .width(82.)
            .selected_text(label(&s.pos.kind))
            .show_ui(ui, |ui| {
                for (k, v) in KINDS {
                    ui.selectable_value(&mut s.pos.kind, k.into(), v);
                }
            });
        if ui
            .add(
                egui::TextEdit::singleline(&mut s.pos.filter)
                    .hint_text("类型、名称、参考号、属性名")
                    .desired_width(if compact { 124. } else { 178. }),
            )
            .changed()
            || old != s.pos.kind
        {
            out.push(Action::Stop)
        }
        if !compact && ui.available_width() >= 175. {
            ui.add(
                egui::Slider::new(&mut s.pos.zoom, 1.0..=12.0)
                    .show_value(false)
                    .text("缩放"),
            );
        } else {
            if ui.small_button("−").on_hover_text("缩小时间轴").clicked() {
                s.pos.zoom = (s.pos.zoom * 0.5).max(1.)
            }
            if ui.small_button("+").on_hover_text("放大时间轴").clicked() {
                s.pos.zoom = (s.pos.zoom * 2.).min(12.)
            }
        }
    });
    let saves = s.matched();
    if !saves.is_empty() {
        let (r, resp) =
            ui.allocate_exact_size(vec2(ui.available_width(), 31.), Sense::click_and_drag());
        let n = saves.len();
        let len = ((n as f32 / s.pos.zoom.max(1.)).ceil() as usize).clamp(1, n);
        let idx = saves
            .iter()
            .position(|v| Some(v.sesno) == s.pos.cursor)
            .unwrap_or(0);
        let start = idx.saturating_sub(len / 2).min(n - len);
        let x = |i: usize| r.left() + 7. + (i as f32 / (len - 1).max(1) as f32) * (r.width() - 14.);
        let y = r.center().y;
        ui.painter().hline(
            r.x_range(),
            y,
            Stroke::new(1., ui.visuals().weak_text_color()),
        );
        let dense = (r.width() / len as f32) < 6.;
        for (i, row) in saves[start..start + len].iter().enumerate() {
            let pt = egui::pos2(x(i), y);
            let active = Some(row.sesno) == s.pos.cursor;
            let color = if active {
                Tokens::of(ui.visuals().dark_mode).workbench().accent
            } else {
                ui.visuals().text_color()
            };
            let radius = if active {
                5.
            } else if dense {
                1.
            } else {
                3.
            };
            if row.attribute_only && !active {
                ui.painter()
                    .circle_stroke(pt, radius, Stroke::new(1., color));
            } else {
                ui.painter().circle_filled(pt, radius, color);
            }
            if s.pos.a == Some(row.sesno) || s.pos.b == Some(row.sesno) {
                let a = s.pos.a == Some(row.sesno);
                let pos = if dense {
                    pt + vec2(if a { -5. } else { 5. }, -3.)
                } else {
                    pt - vec2(0., 4.)
                };
                ui.painter().text(
                    pos,
                    egui::Align2::CENTER_BOTTOM,
                    if a { "A" } else { "B" },
                    egui::TextStyle::Small.resolve(ui.style()),
                    color,
                );
            }
        }
        if let Some(p) = resp.hover_pos().or_else(|| resp.interact_pointer_pos()) {
            let i = (((p.x - r.left() - 7.) / (r.width() - 14.).max(1.)).clamp(0., 1.)
                * (len - 1) as f32)
                .round() as usize
                + start;
            let save = saves[i];
            if (resp.clicked() || resp.dragged())
                && Some(save.sesno) != s.target
                && Some(save.sesno) != s.pos.cursor
            {
                out.push(Action::Seek(save.sesno))
            }
            resp.on_hover_text(format!(
                "保存 {}  {}  {}  {}",
                save.sesno,
                save.session_time.as_deref().unwrap_or("时间未知"),
                save.user,
                save.comment
            ));
        }
        if !ui.ctx().text_edit_focused() {
            if ui.input(|i| i.key_pressed(egui::Key::ArrowLeft)) && idx > 0 {
                out.push(Action::Seek(saves[idx - 1].sesno))
            }
            if ui.input(|i| i.key_pressed(egui::Key::ArrowRight)) && idx + 1 < n {
                out.push(Action::Seek(saves[idx + 1].sesno))
            }
        }
    }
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
                        .desired_width(63.)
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
        if ui
            .add_enabled(s.pair().is_some(), egui::Button::new("对比"))
            .clicked()
        {
            out.push(Action::Compare)
        }
        if field(ui, &mut s.time_input, "YYYY-MM-DD HH:mm:ss", 170.)
            || ui.button("时间定位").clicked()
        {
            out.push(Action::Resolve(s.time_input.trim().into()))
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.weak(format!(
            "已显示 {} 帧 · 几何读取 {} · 复用 {} · 取消 {}",
            s.displayed, s.queries, s.reuse, s.canceled
        ));
        if let Some(sc) = &s.scene {
            let m = &sc.frame(s.view.side).metrics;
            ui.weak(format!(
                "清单 {} ms · 历史树 {} ms · 几何 {} ms · 视口 {} ms",
                m.manifest_ms, m.tree_ms, m.geometry_ms, s.viewport_ms
            ));
        }
    });
}
